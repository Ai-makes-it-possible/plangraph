//! `plangraph land-queue tick`: put every open pull request that passes the landing rule
//! (D-7658) into the GitHub merge queue, then stop the test runs nobody needs (D-7745). It acts
//! only with `PG_LAND_QUEUE_MODE=act`; every other value, and none, is the shadow. It removes no
//! queue entry and reruns nothing.
mod checks;
#[cfg(all(test, unix))]
mod checks_tests;
mod collect;
mod git;
mod handover;
#[cfg(all(test, unix))]
mod joined_tests;
pub(crate) mod judge;
mod pace;
#[cfg(all(test, unix))]
mod pace_tests;
mod parts;
#[cfg(all(test, unix))]
mod planned_tests;
mod send;
pub(crate) mod state;
mod stops;
#[cfg(all(test, unix))]
mod stops_tests;
#[cfg(all(test, unix))]
mod tests;
mod votes;

use crate::{
    ci_watch::github::{self, Gh, Github},
    feeder::{SlowKeeper, Transport},
    land::{main_gh, main_state::Answer, queue_admit},
    pull_requests::{self, public},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const USAGE: &str = "usage: plangraph land-queue tick (to queue, set PG_LAND_QUEUE_MODE=act; to narrow queueing, set PG_LAND_QUEUE_ACT_PR=<number|batches>; to stop obsolete runs, set PG_LAND_QUEUE_STOPS=act)";
/// All GitHub reads of one tick share this limit.
const READ_LIMIT: Duration = Duration::from_secs(120);

/// Queue admission: its arguments, and the hook it calls right before the mutation.
pub(crate) type Admit<'a> = dyn FnMut(&[String], &mut dyn FnMut() -> Result<(), String>) -> Result<Vec<String>, String>
    + 'a;

/// What one tick runs on.
pub(crate) struct Ctx<'a> {
    pub home: &'a Path,
    pub run_state: &'a Path,
    pub review_mirror: Option<std::path::PathBuf>,
    pub repo: &'a Path,
    pub slug: &'a str,
    pub act: bool,
    pub selection: handover::Selection,
    pub stops_act: bool,
    pub now: i64,
    pub python: &'a (dyn Fn() -> Command + Sync),
    /// Sources that failed before the tick could start.
    pub unread: Vec<String>,
}

/// Every item key the Keeper holds, with when the item was created where the Keeper says so.
pub(crate) type Items = BTreeMap<String, Option<i64>>;

/// What a tick reads and writes outside the checkout and its own files.
pub(crate) struct World<'a> {
    pub gh: &'a mut dyn Github,
    pub main: &'a mut dyn FnMut() -> Answer,
    pub items: &'a mut dyn FnMut() -> Result<Items, String>,
    pub admit: &'a mut Admit<'a>,
    /// Waits between the two readings of the run list.
    pub wait: &'a dyn Fn(Duration),
}

/// The outcome of one pull request in the tick's record.
struct Entry {
    refusals: Vec<&'static str>,
    queued: bool,
    detail: Option<String>,
}

/// Judge one tick and send the fit heads. `None` means another tick holds the lock.
pub(crate) fn tick(ctx: &Ctx<'_>, world: &mut World<'_>) -> Result<Option<Value>, String> {
    let dir = state::dir(ctx.home);
    std::fs::create_dir_all(&dir).map_err(|error| format!("state folder: {}", error.kind()))?;
    let _lock = match crate::atomic::try_lock(&dir.join("tick")) {
        Ok(lock) => lock,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
        Err(error) => return Err(format!("tick lock: {}", error.kind())),
    };
    let (mut unread, mut pulls) = (ctx.unread.clone(), Vec::new());
    let mut handover_moves = Vec::new();
    if ctx.selection == handover::Selection::Invalid {
        unread.push(handover::INVALID_SELECTION.into());
    }
    let handed = match handover::read(ctx, world.gh, &mut unread, &mut pulls, &mut handover_moves) {
        Ok(handed) => Some(handed),
        Err(error) => {
            eprintln!(
                "land-queue: unreadable batch handovers: {}",
                public(&error, ctx.home)
            );
            unread.push("batch-handovers".into());
            None
        }
    };
    if let Some(handed) = handed
        .as_ref()
        .filter(|_| ctx.unread.is_empty() && ctx.selection != handover::Selection::Invalid)
    {
        match collect::sources(ctx, world) {
            Ok(sources) => judge_all(ctx, world, sources, handed, &mut unread, &mut pulls),
            Err(failed) => unread.extend(failed),
        }
    }
    // After the queue is filled: stop the test runs nobody needs.
    let mut stopped = Vec::new();
    if ctx.unread.is_empty() {
        let (rows, read) = stops::step(ctx, world.gh, world.wait);
        if let Err(error) = read {
            let error = public(&error, ctx.home);
            eprintln!("land-queue: unreadable test-runs: {error}");
            unread.push("test-runs".into());
        }
        stopped = rows;
    }
    handover::record_unreadable(ctx, &handed.unwrap_or_default(), &unread, &mut pulls);
    let mode = if ctx.act { "act" } else { "shadow" };
    let carried = state::refusal_times(&dir, &mut pulls, ctx.now, !unread.is_empty(), ctx.act);
    let mut record = json!({"at": ctx.now, "mode": mode,
        "unreadable": unread, "pulls": pulls, "stops": stopped});
    if !handover_moves.is_empty() {
        record["handover_moves"] = json!(handover_moves);
    }
    if !carried.is_empty() {
        record["unobserved_refusals"] = json!(carried);
    }
    let preview = if ctx.act {
        let shadow = record["pulls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["act"] == false)
            .cloned()
            .collect::<Vec<_>>();
        (!shadow.is_empty()).then(|| {
            let mut report = record.clone();
            report["mode"] = json!("preview");
            report["pulls"] = json!(shadow);
            report
        })
    } else {
        Some(record.clone())
    };
    state::publish(&dir, &record, preview.as_ref())?;
    Ok(Some(record))
}

/// Judge every candidate oldest first and pass each fit one to queue admission.
fn judge_all(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    mut sources: collect::Sources,
    handed: &handover::Handovers,
    unread: &mut Vec<String>,
    rows: &mut Vec<Value>,
) {
    let candidates = match collect::candidates(ctx, world, &mut sources, handed) {
        Ok(candidates) => candidates,
        Err(error) => {
            eprintln!(
                "land-queue: unreadable writer-families: {}",
                public(&error, ctx.home)
            );
            unread.push("writer-families".into());
            return;
        }
    };
    let observations =
        handover::observe(ctx, world, &mut sources, handed, &candidates, rows, unread);
    let mut queued_code = collect::queued_code(&sources.queue, &candidates);
    let mut shadow_code = queued_code.clone();
    let (mut stopped, mut third, mut shadow_third) = (false, None, None);
    let blocked_by_handover = ctx.selection.blocked_by_handover(unread);
    for candidate in &candidates {
        if observations.contains(&candidate.number) {
            continue;
        }
        let act = ctx.act
            && ctx
                .selection
                .allows(candidate.number, &candidate.head, handed);
        let queued = sources.queue.get(&candidate.number);
        let in_queue = queued.is_some_and(|entry| entry.head == candidate.head);
        let code = if act {
            &mut queued_code
        } else {
            &mut shadow_code
        };
        let third = if act { &mut third } else { &mut shadow_third };
        let missing_pick = ctx
            .selection
            .missing_pick(candidate.number, &candidate.head, handed);
        let mut entry = match &candidate.facts {
            Err(cause) => {
                let mut refusals = judge::listed_refusals(&candidate.listed);
                refusals.push("unreadable");
                Entry {
                    refusals,
                    queued: false,
                    detail: Some(cause.clone()),
                }
            }
            Ok(facts) => {
                let place = judge::Place {
                    in_queue,
                    sent_before: sources.receipts.sent(candidate.number, &candidate.head)
                        || handed
                            .get(&candidate.number)
                            .and_then(|row| row.queued_at(&candidate.head))
                            .is_some(),
                    queued_code: code.len() - usize::from(code.contains(&candidate.number)),
                };
                let refusals = judge::judge(&candidate.listed, facts, place, &sources.known);
                let mut entry = Entry {
                    refusals,
                    queued: false,
                    detail: None,
                };
                let behind_two = !in_queue && !facts.spec_only;
                if entry.refusals.is_empty() && behind_two && place.queued_code == pace::ALWAYS {
                    let room = *third.get_or_insert_with(|| {
                        let fits = pace::third_fits(world.gh, &sources.queue, code);
                        fits.unwrap_or_else(|error| {
                            let error = public(&error, ctx.home);
                            eprintln!("land-queue: unreadable merge-runs: {error}");
                            unread.push("merge-runs".into());
                            false
                        })
                    });
                    if !room {
                        entry.refusals.push("pace");
                    }
                }
                // A queued head needs no send; the shadow still asks about it.
                if act && blocked_by_handover {
                    entry.refusals.push("unreadable");
                } else if entry.refusals.is_empty()
                    && !missing_pick
                    && !candidate.missing_handover
                    && !(act && (queued.is_some() || stopped))
                {
                    let sent =
                        send::send(ctx, world, &mut sources, candidate, &mut entry, unread, act);
                    stopped |= sent.stop;
                    if sent.counts && !facts.spec_only {
                        code.insert(candidate.number);
                    }
                }
                entry
            }
        };
        if missing_pick {
            entry.refusals.push("missing-pick");
        }
        if candidate.missing_handover {
            entry.refusals.push("missing-handover");
        }
        let mut row = json!({"pr": candidate.number, "head": candidate.head,
            "refusals": entry.refusals, "queued": entry.queued, "in_queue": in_queue, "act": act});
        if let Some(detail) = entry.detail {
            row["detail"] = json!(public(&detail, ctx.home));
        }
        rows.push(row);
    }
    handover::read_back(ctx, world, handed, &mut sources, rows, unread);
    if ctx.act {
        if let Err(error) = sources.checks.save() {
            eprintln!("land-queue: checks.json not written: {error}");
        }
    }
}

/// Every item the Keeper holds, with the time it was made.
fn keeper_items(keeper: &dyn Transport) -> Result<Items, String> {
    let snapshot = keeper.call(
        "snapshot?fmt=json&fields=state,created_at&blocks=items",
        None,
    )?;
    snapshot["items"]
        .as_array()
        .ok_or("keeper snapshot missing items")?
        .iter()
        .map(|item| {
            let key = item["key"].as_str().ok_or("keeper item without a key")?;
            let created = item["created_at"]
                .as_str()
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .map(|at| at.timestamp());
            Ok((key.to_owned(), created))
        })
        .collect()
}

/// Run one tick against GitHub, the Keeper and the checkout in the working directory.
/// Renew a configured runner pool after landing work in act mode.
fn execute(home: &Path, env: &BTreeMap<String, String>) -> Result<i32, String> {
    let repo = std::env::current_dir().map_err(|_| "working directory unavailable")?;
    let slug = pull_requests::repository(env, &repo)?;
    let mut unread = Vec::new();
    match pull_requests::token(env) {
        Ok(Some(token)) => pull_requests::use_only(&token),
        Ok(None) => {}
        Err(error) => {
            eprintln!("land-queue: unreadable token: {}", public(&error, home));
            unread.push("token".to_owned());
        }
    }
    github::set_deadline(Instant::now() + READ_LIMIT);
    let (named, ledger) = main_gh::repo_and_ledger(home, Some(&slug), "main")?;
    let matrix = main_gh::matrix_from_toml(main_gh::MATRIX)?;
    let python = || {
        let mut command = pg_worker_core::writer_families::python_command(Some(&repo));
        command.env("PYTHONDONTWRITEBYTECODE", "1");
        command
    };
    let selection = handover::Selection::parse(env.get("PG_LAND_QUEUE_ACT_PR").map(String::as_str))
        .unwrap_or_else(|error| {
            eprintln!("land-queue: {error}");
            handover::Selection::Invalid
        });
    let run_state = pg_worker_core::spawn_state::resolve_state(None, |key| match key {
        "HOME" | "USERPROFILE" => Some(home.as_os_str().to_owned()),
        _ => env.get(key).map(Into::into),
    })?;
    let ctx = Ctx {
        home,
        run_state: &run_state,
        review_mirror: votes::configured_mirror(&home.join(".local/share/plangraph")),
        repo: &repo,
        slug: &slug,
        act: env
            .get("PG_LAND_QUEUE_MODE")
            .is_some_and(|mode| mode == "act"),
        selection,
        stops_act: env
            .get("PG_LAND_QUEUE_STOPS")
            .is_some_and(|mode| mode == "act"),
        now: chrono::Utc::now().timestamp(),
        python: &python,
        unread,
    };
    let mut gh = Gh { repo: slug.clone() };
    let record = tick(
        &ctx,
        &mut World {
            gh: &mut gh,
            main: &mut || {
                main_gh::answer_for_mode(named.clone(), "main", ledger.clone(), &matrix, ctx.act)
            },
            items: &mut || {
                keeper_items(&SlowKeeper {
                    env,
                    max_time_secs: 20,
                })
            },
            admit: &mut |args, hook| queue_admit::run_hooked(home, args, hook),
            wait: &std::thread::sleep,
        },
    )?;
    let Some(record) = record else {
        println!("land-queue: another tick is running");
        return Ok(0);
    };
    for row in record["pulls"].as_array().into_iter().flatten() {
        let state = match (row["queued"] == true, row["act"] == true) {
            _ if row["merged"] == true => "merged",
            _ if row["in_queue"] == true => "in queue",
            (true, true) => "queued",
            (true, false) => "would queue",
            (false, _) => "waits",
        };
        println!("#{} {state} {}", row["pr"], row["refusals"]);
    }
    for row in record["stops"].as_array().into_iter().flatten() {
        println!("run {} {} {}", row["run"], row["outcome"], row["reason"]);
    }
    println!("unreadable: {}", record["unreadable"]);
    if ctx.act && ctx.unread.is_empty() {
        crate::runner::queue::refresh_due(home, env, &mut gh).unwrap_or_else(|error| {
            eprintln!("land-queue: pool refresh: {}", public(&error, home));
        });
    }
    Ok(0)
}

/// Dispatch `plangraph land-queue`. An unreadable source is recorded and raised by the check
/// `landing.queue`, so the unit itself fails only when the tick cannot record.
pub fn run(home: &Path, env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    if args != ["tick"] {
        eprintln!("{USAGE}");
        return 2;
    }
    execute(home, env).unwrap_or_else(|error| {
        eprintln!("land-queue: {}", public(&error, home));
        2
    })
}
