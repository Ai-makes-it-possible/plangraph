//! Hourly throughput collection in the landing database, with UTC daily rollups.
mod ancestry;
#[cfg(unix)]
pub(crate) mod batches;
mod closed_items;
mod completions;
mod database;
mod database_hours;
mod items_landed;
pub use items_landed::items_landed;
mod landings;
#[cfg(unix)]
pub(crate) mod page;
mod readiness;
mod report;
mod runs;
mod sources;
mod subscriptions;
pub mod weekly;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const HOUR: i64 = 3600;
const BASELINE_START: &str = "2026-11-20T00:00:00Z";
pub(crate) const DEFAULT_PROJECT: &str = "plangraph";
pub(crate) const ENV_FILE: &str = ".config/plangraph/throughput.env";
type Env = BTreeMap<String, String>;

#[derive(Default)]
struct Hour {
    commits: u64,
    items_closed: u64,
}

struct Arrival {
    sha: String,
    at: i64,
    commits: u64,
    /// Every commit the arrival made reachable, oldest first, with its parents.
    members: Vec<(String, Vec<String>)>,
    items: Vec<String>,
    /// How many parts the lander recorded for the landing this arrival stands for; `None` for a plain arrival.
    parts: Option<usize>,
    /// The part heads the landing's history shows; `None` for a plain arrival.
    part_heads: Option<Vec<String>>,
}

fn git(args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    let output = pg_worker_core::host_command::output(
        command.args(args),
        std::time::Duration::from_secs(30),
    )
    .map_err(|e| format!("cannot read main history: {e}"))?;
    String::from_utf8(output).map_err(|_| "non-UTF8 Git response".into())
}

/// Read the parent graph with a deadline and without the one-megabyte probe output cap.
fn git_ancestry(reference: &str) -> Result<String, String> {
    use std::{
        io,
        time::{Duration, Instant},
    };
    let mut command = Command::new("git");
    pg_worker_core::host_command::isolate_git(&mut command);
    command.args([
        "rev-list",
        "--parents",
        "--topo-order",
        "--reverse",
        "--end-of-options",
        reference,
    ]);
    let deadline = Instant::now() + Duration::from_secs(30);
    pg_worker_core::host_command::capture_until(
        &mut command,
        Some((deadline, deadline)),
        &mut false,
        false,
        |output| {
            if !output.status.success() {
                return Err(io::Error::other("git rev-list failed"));
            }
            String::from_utf8(output.stdout).map_err(io::Error::other)
        },
    )
    .map_err(|error| format!("cannot read main ancestry: {error}"))
}

/// Collect candidate item keys in a validated Git range.
fn plan_items(range: &str, project: &str) -> Result<Vec<String>, String> {
    Ok(
        git(&["log", "--format=%(trailers:key=Plan-Item,valueonly)", range])?
            .lines()
            .map(str::trim)
            .filter_map(|value| {
                let (owner, key) = value.split_once(':')?;
                (owner == project
                    && !key.is_empty()
                    && key
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte)))
                .then(|| value.to_owned())
            })
            .collect(),
    )
}

/// Collect first-parent arrivals and the commit ranges they introduced.
fn arrivals(reference: &str, project: &str, start: i64, end: i64) -> Result<Vec<Arrival>, String> {
    let revision = git(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{reference}^{{commit}}"),
    ])?;
    let lines = git(&[
        "log",
        "--first-parent",
        "--reverse",
        "--format=%H %ct %P",
        &format!("--since-as-filter=@{start}"),
        &format!("--until=@{}", end - 1),
        revision.trim(),
    ])?;
    lines.lines().map(|line| arrival(line, project)).collect()
}

/// Read one first-parent arrival from its `%H %ct %P` line.
fn arrival(line: &str, project: &str) -> Result<Arrival, String> {
    let mut fields = line.split_whitespace();
    let sha = fields.next().ok_or("landing SHA missing")?;
    let at = fields
        .next()
        .and_then(|value| value.parse::<i64>().ok())
        .ok_or("invalid Git time")?;
    let parents: Vec<String> = fields.map(str::to_owned).collect();
    let range = parents
        .first()
        .map_or_else(|| sha.to_owned(), |parent| format!("{parent}..{sha}"));
    let members: Vec<(String, Vec<String>)> = git(&["rev-list", "--parents", "--reverse", &range])?
        .lines()
        .map(|line| {
            let mut fields = line.split_whitespace().map(str::to_owned);
            (fields.next().unwrap_or_default(), fields.collect())
        })
        .collect();
    Ok(Arrival {
        sha: sha.into(),
        at,
        commits: members.len() as u64,
        members,
        items: plan_items(&range, project)?,
        parts: None,
        part_heads: None,
    })
}

/// The landings of earlier ticks whose lookup failed. A commit the checkout no longer holds
/// stays a gap.
fn retries(db: &database::Db, repo: &str, project: &str) -> Result<Vec<Arrival>, String> {
    Ok(db
        .pending_lookups(repo)?
        .iter()
        .filter_map(|sha| {
            let line = git(&["log", "-1", "--format=%H %ct %P", sha]).ok()?;
            arrival(line.trim(), project).ok()
        })
        .collect())
}

/// What each landing in the window brought to main, at the landing's own time, and which part heads it held. The
/// lander builds a train by merging each part's head, so the parts are the second parents of the merges on the
/// first-parent chain from the train's base to its tip: for a merging landing the chain is `first-parent..second-
/// parent` of the landed merge, for a tested fast-forward `latest recorded landing in the ancestry..landed` (never a
/// landing chosen by clock). A head that reached main on its own is no such second parent, so it never counts. The
/// landed SHA must lie on the selected main ref, and the number of parts found must equal the number the lander
/// recorded, else the join stays unverified. A landing with no verified base joins nothing here.
fn train_arrivals(
    db: &database::Db,
    repo: &str,
    reference: &str,
    start: i64,
    end: i64,
) -> Result<Vec<Arrival>, String> {
    let landings = db.landings(repo)?;
    if !landings
        .iter()
        .any(|landing| (start..end).contains(&landing.at))
    {
        return Ok(Vec::new());
    }
    let main = git(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{reference}^{{commit}}"),
    ])?;
    let history = git_ancestry(main.trim())?;
    let locations = ancestry::locations(&history, &landings);
    let mut trains = Vec::new();
    for landing in &landings {
        let (sha, at, parts) = (&landing.sha, &landing.at, &landing.parts);
        if !(start..end).contains(at) {
            continue;
        }
        let Some(location) = locations.get(sha.as_str()) else {
            continue;
        };
        // A merge commit names its own base: the first parent is main as the train met it, so what the merge
        // brought is exactly `first-parent..landed`, whatever else landed before. A fast-forward has no such
        // record: its base is the latest recorded landing in its ancestry (the one no other ancestor landing
        // descends from), and none means no verified base.
        // The lander's mode says which: a tested fast-forward lands the tip of a chain that may itself end in a
        // merge, so only the merging modes name their base in the first parent.
        let merging = matches!(
            landing.mode.as_deref(),
            Some("train-pr-merge" | "single-pr")
        );
        let (base, tip) = match location.parents.as_slice() {
            [first, second, ..] if merging => (first.as_str(), second.as_str()),
            _ => {
                let Some(base) = location.earlier else {
                    continue;
                };
                (base, sha.as_str())
            }
        };
        let range = format!("{base}..{sha}");
        let Ok(listing) = git(&["rev-list", "--parents", "--reverse", "-n", "20000", &range])
        else {
            continue;
        };
        let members: Vec<(String, Vec<String>)> = listing
            .lines()
            .map(|line| {
                let mut fields = line.split_whitespace().map(str::to_owned);
                (fields.next().unwrap_or_default(), fields.collect())
            })
            .collect();
        let merges = git(&[
            "log",
            "--first-parent",
            "--merges",
            "--format=%P",
            &format!("{base}..{tip}"),
        ])
        .unwrap_or_default();
        let mut part_heads: Vec<String> = merges
            .lines()
            .flat_map(|parents| parents.split_whitespace().skip(1).map(str::to_owned))
            .collect();
        if part_heads.is_empty() {
            // A train of one part with no merge: its tip is the part's head.
            part_heads.push(tip.to_owned());
        }
        trains.push(Arrival {
            sha: sha.clone(),
            at: *at,
            commits: members.len() as u64,
            members,
            items: Vec::new(),
            parts: *parts,
            part_heads: Some(part_heads),
        });
    }
    Ok(trains)
}

fn timestamp(text: &str) -> Result<i64, String> {
    DateTime::parse_from_rfc3339(text)
        .map(|date| date.timestamp())
        .map_err(|_| "expected an RFC3339 timestamp".into())
}

fn read_input(path: &Path) -> Result<Value, String> {
    let data = fs::read(path).map_err(|e| format!("cannot read throughput input: {e}"))?;
    serde_json::from_slice(&data).map_err(|e| format!("invalid throughput input: {e}"))
}

/// Collect Git and external evidence before opening the database write transaction.
fn collect(
    db: &database::Db,
    env: &Env,
    repo: &str,
    project: &str,
    reference: &str,
    keeper: &Path,
    window: std::ops::Range<i64>,
) -> Result<Value, String> {
    let (start, end) = (window.start, window.end);
    if start < 0 || start % HOUR != 0 || end <= start || end - start > 31 * 24 * HOUR {
        return Err(
            "collection requires an hour-aligned start and a range of at most 31 days".into(),
        );
    }
    db.check_landing()?;
    let mut hours: BTreeMap<_, _> = (start..end)
        .step_by(HOUR as usize)
        .map(|t| (t, Hour::default()))
        .collect();
    // A queue commit can be prepared before the current collection window.
    let mut arrivals = arrivals(
        reference,
        project,
        start.saturating_sub(2 * HOUR).max(0),
        end,
    )?;
    let trains = train_arrivals(db, repo, reference, start, end)?;
    let older = retries(db, repo, project)?;
    let queue = landings::collect(repo, project, reference, &arrivals, &older);
    arrivals.retain(|arrival| window.contains(&arrival.at));
    for arrival in &arrivals {
        hours
            .get_mut(&(arrival.at.div_euclid(HOUR) * HOUR))
            .ok_or("landing outside collection window")?
            .commits += arrival.commits;
    }
    let (snapshot, items, keeper_source) =
        closed_items::closed_items(db, repo, project, keeper, start..end, &mut hours)?;
    // Hours that get their item count only now also get the releases observed in them.
    let from = items.older.keys().next().map_or(start, |hour| *hour);
    let live = completions::releases(&snapshot, project, from..end);
    let (inputs, records) = runs::Inputs::load_for_tick(env, end);
    let mut sources = Vec::from(records);
    sources.push(keeper_source);
    sources.push(landings::state(reference, &queue));
    db.store(
        repo,
        end,
        &hours,
        (&arrivals, &trains),
        (&queue, &live),
        (&inputs, &items, &mut sources),
    )?;
    let display =
        |seconds| DateTime::<Utc>::from_timestamp(seconds, 0).map(|time| time.to_rfc3339());
    Ok(json!({
        "hours": hours.len(), "from": display(start), "through": display(end),
        "sources": sources::output(&sources),
    }))
}

fn database_path(home: &Path, env: &Env) -> PathBuf {
    if let Some(path) = env.get("PLANGRAPH_LANDING_DB").filter(|p| !p.is_empty()) {
        return path.into();
    }
    env.get("XDG_DATA_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"))
        .join("plangraph/landing-telemetry.sqlite3")
}

/// Dispatch collection, observation, export and report operations.
fn execute(home: &Path, env: &Env, args: &[String]) -> Result<Value, String> {
    let db = database::Db(database_path(home, env));
    match args {
        [verb, repo, project, reference, keeper, start, end] if verb == "collect" => collect(
            &db, env, repo, project, reference, Path::new(keeper), timestamp(start)?..timestamp(end)?,
        ),
        [verb, repo] if verb == "report" => db.report(repo),
        [verb, checkout] if verb == "export-quota" => {
            subscriptions::export(env, Path::new(checkout))
        }
        [verb, repo, project, keeper] if verb == "observe-ready" => {
            readiness::observe(&db, env, repo, project, Path::new(keeper))
        }
        [verb, repo, project, reference, keeper] if verb == "tick" => {
            let end = Utc::now().timestamp().div_euclid(HOUR) * HOUR;
            db.check_landing()?;
            let configured = timestamp(env.get("PLANGRAPH_THROUGHPUT_START")
                .map_or(BASELINE_START, String::as_str))?;
            let start = db.through(repo)?.map(|through| {
                (through.div_euclid(HOUR) * HOUR).min(end - 2 * HOUR)
            }).unwrap_or(configured);
            let end = end.min(start.saturating_add(31 * 24 * HOUR));
            collect(&db, env, repo, project, reference, Path::new(keeper), start..end)
        }
        _ => Err("usage: plangraph throughput collect FORGE_REPO KEEPER_PROJECT MAIN_REF KEEPER_SNAPSHOT FROM_UTC UNTIL_UTC | throughput tick FORGE_REPO KEEPER_PROJECT MAIN_REF KEEPER_SNAPSHOT | throughput observe-ready FORGE_REPO KEEPER_PROJECT KEEPER_SNAPSHOT | throughput export-quota REPO_CHECKOUT | throughput report FORGE_REPO".into()),
    }
}

pub fn run(home: &Path, env: &Env, args: &[String]) -> i32 {
    match execute(home, env, args) {
        Ok(result) => {
            println!("{result}");
            0
        }
        Err(reason) => {
            eprintln!("throughput: {reason}");
            2
        }
    }
}
