//! An item in review has a review run, or it goes back to open.
//!
//! The check reads the state itself, so it covers every way into `in_review`. For a lane with a
//! known head and a tier that needs a review it starts `plangraph review` once per head. An item
//! that stays 30 minutes without a running or finished review goes back to open with the reason.

use super::{operational::sources, Context, Observation};
use crate::feeder::{SlowKeeper, Transport};
use crate::keeper_policy::{evidence_head, is_commit_id};
use crate::oversight::finding::{Severity, Signal};
use crate::watchers::passthrough_names;
#[cfg(target_os = "linux")]
use pg_worker_core::priority::Class;
use pg_worker_core::run::record::{releases_ownership, valid_item_key};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(in crate::oversight) const ID: &str = "item.review";
const STALE: i64 = 1_800;
/// Bounds of one pass, so a backlog neither floods the review hosts nor exceeds the check time.
const STARTS: usize = 6;
const RETURNS: usize = 10;
const BUDGET: Duration = Duration::from_secs(20);
const SNAPSHOT: &str = "snapshot?fmt=json&open=1&blocks=items&fields=state,kind,track,review_tier,epoch,evidence,reviews,reviewer_run,note,updated_at";
const CONFIG: &str = ".local/share/plangraph/keeper.json";
/// One file per started review, written before the start so a killed pass does not repeat it.
const LAUNCHED: &str = ".local/state/plangraph/item-review";
/// The note line that `review_return` writes and the alarm is read back from.
const RETURNED: &str = "Back to open";

/// What the check remembers about one item between passes.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Seen {
    epoch: i64,
    head: String,
    /// When the item last had a review, entered review or had one started.
    since: i64,
    started: bool,
}

/// The registered checkout of one project.
struct Repo {
    path: String,
    reference: String,
}

/// The commit that an imported decision names in the note when it records no commit evidence.
fn noted_head<'a>(item: &'a Value, key: &str) -> Option<&'a str> {
    let note = item["note"].as_str()?;
    let marker = format!("Closes {key}@");
    let mut found = None;
    for line in note.lines() {
        // A commit named before the item was returned belongs to the earlier review.
        if line.starts_with(RETURNED) {
            found = None;
        }
        for (at, _) in line.match_indices(&marker) {
            let rest = &line[at + marker.len()..];
            let length = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
            if (7..=40).contains(&length) {
                found = Some(&rest[..length]);
            }
        }
    }
    found
}

/// Whether a run record is a review of this head for this item, running or finished.
fn reviews(run: &Value, key: &str, head: &str) -> bool {
    let named = run["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&run["item_key"]))
        .any(|named| named == key);
    let status = run["status"].as_str().unwrap_or_default();
    // An orphaned seat keeps its ownership for reconciliation but no longer reviews anything.
    run["role"] == "review"
        && named
        // Git reads an abbreviated ID in either case.
        && run["head_sha"].as_str().is_some_and(|reviewed| {
            reviewed
                .get(..head.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(head))
        })
        && (status == "completed" || (status != "orphaned" && !releases_ownership(status)))
}

/// The repository map of the Keeper's own configuration.
fn repos(ctx: &Context<'_>) -> Result<BTreeMap<String, Repo>, String> {
    let bytes = ctx
        .probe
        .read_file(&ctx.home.join(CONFIG))?
        .ok_or("the Keeper configuration is absent")?;
    let config: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "the Keeper configuration is not JSON".to_owned())?;
    let repos = config["repos"]
        .as_object()
        .ok_or("the Keeper configuration has no repos")?;
    Ok(repos
        .iter()
        .filter_map(|(project, entry)| {
            let path = entry.as_str().or_else(|| entry["path"].as_str())?;
            let reference = entry["ref"].as_str().unwrap_or("main");
            Some((
                project.clone(),
                Repo {
                    path: path.to_owned(),
                    reference: reference.to_owned(),
                },
            ))
        })
        .collect())
}

/// Start one review in its own user unit, which outlives this short-lived check.
///
/// The first of the project's registered checkouts that holds the head is used.
fn start(ctx: &Context<'_>, checkouts: &[&Repo], key: &str, head: &str) -> Result<(), String> {
    let git = |repo: &Repo, args: &[&str]| -> Result<String, String> {
        let output = ctx
            .probe
            .run("git", &[&["-C", repo.path.as_str()], args].concat())?;
        let text = output.stdout.trim().to_owned();
        if output.code == Some(0) && is_commit_id(&text) {
            Ok(text)
        } else {
            Err("the head is not in the registered repository".into())
        }
    };
    let commit = format!("{head}^{{commit}}");
    let (repo, head) = checkouts
        .iter()
        .find_map(|repo| {
            let found = git(repo, &["rev-parse", "--verify", &commit]).ok()?;
            Some((*repo, found))
        })
        .ok_or("the head is not in the registered repository")?;
    let mut base = git(repo, &["merge-base", &repo.reference, &head])?;
    // A head that already landed has no range against the target; review its own change.
    if base == head {
        base = git(repo, &["rev-parse", "--verify", &format!("{head}^1")])?;
    }
    let binary = std::env::current_exe().map_err(|error| error.to_string())?;
    let digest = format!("{:x}", Sha256::digest(format!("{key}\n{head}")));
    let mut args: Vec<String> = ["--user", "--collect", "--quiet", "--service-type=exec"]
        .map(str::to_owned)
        .into();
    #[cfg(target_os = "linux")]
    args.extend(pg_worker_core::priority::unit_properties(Class::AGENT));
    args.push(format!("--unit=plangraph-item-review-{}", &digest[..16]));
    args.push(format!("--working-directory={}", repo.path));
    // `-E NAME` takes each value from systemd-run's own environment, not from the command line.
    for name in passthrough_names(std::env::vars_os().map(|(name, _)| name)) {
        args.extend(["-E".to_owned(), name]);
    }
    args.push("--".to_owned());
    args.push(binary.display().to_string());
    args.extend(
        [
            "review", "--repo", &repo.path, "--head", &head, "--base", &base, "--item", key,
        ]
        .map(str::to_owned),
    );
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match ctx.probe.run("systemd-run", &args)?.code {
        Some(0) => Ok(()),
        _ => Err("the review unit could not start".into()),
    }
}

/// Reserve one start; `Some` is the time of an earlier start of the same submission.
fn reserve(marker: &PathBuf, now: i64) -> Result<Option<i64>, String> {
    let fail = |error: std::io::Error| format!("the review start cannot be recorded: {error}");
    let folder = marker.parent().ok_or("a start marker without a folder")?;
    std::fs::create_dir_all(folder).map_err(fail)?;
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker);
    match created {
        Ok(mut file) => file
            .write_all(now.to_string().as_bytes())
            .map_err(|error| {
                // A marker without its time would read as a start that happened.
                let _ = std::fs::remove_file(marker);
                fail(error)
            })?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let started = std::fs::read_to_string(marker).map_err(fail)?;
            return Ok(Some(
                started.trim().parse().map_or(now, |at: i64| at.min(now)),
            ));
        }
        Err(error) => return Err(fail(error)),
    }
    Ok(None)
}

/// The alarm of one returned item.
fn returned(key: &str, epoch: i64, reason: &str) -> Signal {
    let mut signal = Signal::new(
        &format!("{key}@{epoch}"),
        Severity::Urgent,
        &format!("{key} went from review back to open: {reason}"),
    );
    signal.evidence = json!({"key":key,"epoch":epoch,"reason":reason});
    signal
}

/// The alarm read back from the item, so a lost answer or a killed pass does not lose it.
fn returned_earlier(item: &Value) -> Option<Signal> {
    let (key, epoch) = (item["key"].as_str()?, item["epoch"].as_i64()?);
    let last = item["note"].as_str()?.trim_end().lines().last()?;
    let reason = last.strip_prefix(&format!("{RETURNED} (epoch {epoch}): "))?;
    Some(returned(key, epoch, reason))
}

/// One pass over the items in review.
fn observe(ctx: &Context<'_>, keeper: &dyn Transport) -> Result<Observation, String> {
    let began = Instant::now();
    let snapshot = keeper.call(SNAPSHOT, None)?;
    let items = snapshot["items"]
        .as_array()
        .ok_or("keeper snapshot missing items")?;
    let (runs, unread) = sources::runs(ctx)?;
    let repos = repos(ctx)?;
    let prior: BTreeMap<String, Seen> = if ctx.prior.is_null() {
        BTreeMap::new()
    } else {
        serde_json::from_value(ctx.prior.clone()).map_err(|_| "invalid review checkpoint")?
    };
    let mut ledger = BTreeMap::new();
    let (mut signals, mut failures) = (Vec::new(), Vec::new());
    let (mut starts, mut returns) = (0, 0);
    for item in items {
        // Only a lane is reviewed by an agent; questions and operator tasks wait for people.
        if item["kind"].as_str().is_some_and(|kind| kind != "lane") {
            continue;
        }
        if item["state"] == "open" {
            signals.extend(returned_earlier(item));
        }
        if item["state"] != "in_review" {
            continue;
        }
        let (Some(key), Some(epoch)) = (item["key"].as_str(), item["epoch"].as_i64()) else {
            continue;
        };
        if !valid_item_key(key) {
            continue;
        }
        let recorded = evidence_head(&item["evidence"], &item["epoch"]);
        let head = recorded.or_else(|| noted_head(item, key));
        let entered = item["updated_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map_or(ctx.now, |at| at.timestamp().min(ctx.now));
        let mut seen = prior
            .get(key)
            .filter(|seen| seen.epoch == epoch && seen.head == head.unwrap_or_default())
            .cloned()
            .unwrap_or_else(|| Seen {
                epoch,
                head: head.unwrap_or_default().to_owned(),
                since: entered,
                started: false,
            });
        let tier_none = item["review_tier"] == "none";
        let reviewed = item["reviews"].as_array().is_some_and(|v| !v.is_empty())
            || item["reviewer_run"].as_str().is_some_and(|v| !v.is_empty())
            || head.is_some_and(|head| runs.iter().any(|run| reviews(run, key, head)));
        // A full pass leaves an item waiting: without a start it is not yet overdue.
        let (mut blocked, mut waiting) = (None, false);
        if reviewed {
            seen.since = ctx.now;
        } else if let Some(head) = head.filter(|_| !tier_none && !seen.started) {
            let project = key.split_once(':').map_or("", |(project, _)| project);
            let track = item["track"]
                .as_str()
                .and_then(|track| repos.get(&format!("{project}/{track}")));
            let checkouts: Vec<&Repo> = repos.get(project).into_iter().chain(track).collect();
            if unread.is_some() {
            } else if checkouts.is_empty() {
                blocked = Some(format!("no repository is registered for {project}"));
            } else if starts == STARTS || began.elapsed() > BUDGET {
                waiting = true;
            } else {
                let submission = format!("{key}\n{epoch}\n{head}\n{}", item["updated_at"]);
                let marker = ctx
                    .home
                    .join(LAUNCHED)
                    .join(format!("{:x}", Sha256::digest(submission)));
                match reserve(&marker, ctx.now) {
                    Ok(Some(at)) => {
                        seen.started = true;
                        seen.since = at;
                    }
                    Ok(None) => match start(ctx, &checkouts, key, head) {
                        Ok(()) => {
                            starts += 1;
                            seen.started = true;
                            seen.since = ctx.now;
                        }
                        Err(error) => {
                            // A start that failed may be tried again by the next pass.
                            if let Err(left) = std::fs::remove_file(&marker) {
                                failures.push(format!("{key}: {left}"));
                            }
                            blocked = Some(error);
                        }
                    },
                    Err(error) => {
                        failures.push(format!("{key}: {error}"));
                        ledger.insert(key.to_owned(), seen);
                        continue;
                    }
                }
            }
        }
        let stale = !waiting && ctx.now.saturating_sub(seen.since) >= STALE;
        let short = head.map(|head| &head[..head.len().min(12)]);
        let reason = match short {
            _ if reviewed => None,
            None => Some("it has no commit evidence to review".to_owned()),
            Some(_) if !stale => None,
            Some(_) if tier_none => Some(
                "review tier is none and its commit evidence did not close it in 30 minutes"
                    .to_owned(),
            ),
            Some(head) => Some(match blocked {
                Some(why) => format!("no review of {head} could start: {why}"),
                None => format!("no review of {head} ran within 30 minutes"),
            }),
        };
        // Unreadable run records cannot show that no review runs.
        if let Some(reason) = reason.filter(|_| unread.is_none()) {
            if returns < RETURNS && began.elapsed() <= BUDGET {
                returns += 1;
                // The Keeper refuses when the item moved on since this snapshot.
                let body = json!({"key":key,"epoch":epoch,"updated_at":item["updated_at"],
                    "head":recorded,"reason":reason});
                match keeper.call("review_return?fmt=json", Some(body)) {
                    Ok(_) => {
                        signals.push(returned(key, epoch, &reason));
                        continue;
                    }
                    Err(error) => failures.push(format!("{key}: {error}")),
                }
            }
        }
        ledger.insert(key.to_owned(), seen);
    }
    let blind = unread.into_iter().chain(failures.into_iter().take(3));
    let blind = blind.collect::<Vec<_>>().join(" | ");
    Ok(Observation {
        signals,
        data: json!(ledger),
        complete: blind.is_empty(),
        blind: (!blind.is_empty()).then_some(blind),
    })
}

/// Run one pass against the configured Keeper.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    observe(
        ctx,
        &SlowKeeper {
            env: ctx.env,
            max_time_secs: 8,
        },
    )
}

#[cfg(test)]
#[path = "item_review_tests.rs"]
mod tests;
