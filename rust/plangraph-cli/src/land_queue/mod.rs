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
mod handover_tests;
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

const USAGE: &str =
    "usage: plangraph land-queue tick   (PG_LAND_QUEUE_MODE=act queues; else shadow)";
/// All GitHub reads of one tick share this limit.
const READ_LIMIT: Duration = Duration::from_secs(120);

/// Queue admission: its arguments, and the hook it calls right before the mutation.
pub(crate) type Admit<'a> = dyn FnMut(&[String], &mut dyn FnMut() -> Result<(), String>) -> Result<Vec<String>, String>
    + 'a;

/// What one tick runs on.
pub(crate) struct Ctx<'a> {
    pub home: &'a Path,
    pub repo: &'a Path,
    pub slug: &'a str,
    pub act: bool,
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
    if unread.is_empty() {
        match collect::sources(ctx, world) {
            Ok(sources) => judge_all(ctx, world, sources, &mut unread, &mut pulls),
            Err(failed) => unread = failed,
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
    let record = json!({"at": ctx.now, "mode": if ctx.act { "act" } else { "shadow" },
        "unreadable": unread, "pulls": pulls, "stops": stopped});
    state::publish(&dir, &record, !ctx.act)?;
    Ok(Some(record))
}

/// Judge every candidate oldest first and pass each fit one to queue admission.
fn judge_all(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    mut sources: collect::Sources,
    unread: &mut Vec<String>,
    rows: &mut Vec<Value>,
) {
    let candidates = match collect::candidates(ctx, world, &mut sources) {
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
    let mut queued_code = collect::queued_code(&sources.queue, &candidates);
    let (mut stopped, mut third) = (false, None);
    for candidate in &candidates {
        let listed_in_queue = sources.queue.contains_key(&candidate.number);
        let mut in_queue = listed_in_queue && matches!(&candidate.handover, Ok(None));
        let mut merge = None;
        let entry = match (&candidate.facts, &candidate.handover) {
            (_, &Err(reason)) => {
                let mut refusals = judge::listed_refusals(&candidate.listed);
                refusals.push(reason);
                Entry {
                    refusals,
                    queued: false,
                    detail: None,
                }
            }
            (Err(cause), _) => {
                let mut refusals = judge::listed_refusals(&candidate.listed);
                refusals.push("unreadable");
                Entry {
                    refusals,
                    queued: false,
                    detail: Some(cause.clone()),
                }
            }
            (Ok(facts), Ok(named)) => {
                let place = judge::Place {
                    in_queue: listed_in_queue,
                    sent_before: sources.receipts.sent(
                        candidate.number,
                        &candidate.head,
                        named.as_ref().is_some_and(handover::Named::sent),
                    ),
                    queued_code: queued_code.len()
                        - usize::from(queued_code.contains(&candidate.number)),
                };
                let refusals = judge::judge(&candidate.listed, facts, place, &sources.known);
                let mut entry = Entry {
                    refusals,
                    queued: false,
                    detail: None,
                };
                if let Some(named) = named.as_ref().filter(|_| {
                    entry.refusals.iter().all(|reason| {
                        *reason == "queued-before"
                            || listed_in_queue && matches!(*reason, "ci" | "main-red")
                    })
                }) {
                    match named.observe(ctx, world.gh, &mut sources.receipts, true) {
                        Ok(handover::Readback::Open) if !listed_in_queue => (),
                        Ok(handover::Readback::Open) => entry.refusals.push("merge-readback"),
                        Ok(handover::Readback::Queued) => {
                            in_queue = true;
                            entry.queued = ctx.act;
                            entry.refusals.retain(|reason| *reason != "queued-before");
                            if !facts.spec_only {
                                queued_code.insert(candidate.number);
                            }
                        }
                        Ok(handover::Readback::Merged(landing)) => {
                            merge = Some(landing);
                            entry.refusals.retain(|reason| *reason != "queued-before");
                        }
                        Err(reason) => entry.refusals.push(reason),
                    }
                }
                let behind_two = !listed_in_queue && !in_queue && !facts.spec_only;
                if entry.refusals.is_empty()
                    && merge.is_none()
                    && behind_two
                    && place.queued_code == pace::ALWAYS
                {
                    let room = *third.get_or_insert_with(|| {
                        let fits = pace::third_fits(world.gh, &sources.queue, &queued_code);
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
                if entry.refusals.is_empty()
                    && merge.is_none()
                    && !entry.queued
                    && !(ctx.act && listed_in_queue)
                    && !stopped
                {
                    let sent = send::send(ctx, world, &mut sources, candidate, &mut entry, unread);
                    stopped = sent.stop;
                    if sent.counts && !facts.spec_only {
                        queued_code.insert(candidate.number);
                    }
                    if let Some(named) = named.as_ref().filter(|_| ctx.act && sent.counts) {
                        match named.observe(ctx, world.gh, &mut sources.receipts, true) {
                            Ok(handover::Readback::Queued) => {
                                in_queue = true;
                                entry.queued = true;
                            }
                            Ok(handover::Readback::Merged(landing)) => merge = Some(landing),
                            Ok(handover::Readback::Open) => entry.refusals.push("merge-readback"),
                            Err(reason) => entry.refusals.push(reason),
                        }
                    }
                }
                entry
            }
        };
        let mut row = json!({"pr": candidate.number, "head": candidate.head,
            "refusals": entry.refusals, "queued": entry.queued, "in_queue": in_queue});
        if let Some(detail) = entry.detail {
            row["detail"] = json!(public(&detail, ctx.home));
        }
        if let Some(landing) = merge {
            handover::report_merge(&mut row, landing);
        }
        rows.push(row);
    }
    handover::reconcile_closed(
        ctx,
        world.gh,
        &sources.records.claims,
        &mut sources.receipts,
        rows,
    );
    if let Err(error) = sources.checks.save() {
        eprintln!("land-queue: checks.json not written: {error}");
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
    let python = || pg_worker_core::writer_families::python_command(Some(&repo));
    let ctx = Ctx {
        home,
        repo: &repo,
        slug: &slug,
        act: env
            .get("PG_LAND_QUEUE_MODE")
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
            main: &mut || main_gh::answer_for(named.clone(), "main", ledger.clone(), &matrix),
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
        if let Some(commit) = row["merge_commit"].as_str() {
            println!("#{} merged {commit}", row["pr"]);
            continue;
        }
        let state = match (row["queued"] == true, ctx.act) {
            (true, true) => "queued",
            _ if row["in_queue"] == true => "in queue",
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
