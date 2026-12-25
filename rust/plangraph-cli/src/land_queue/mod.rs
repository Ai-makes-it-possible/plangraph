//! `plangraph land-queue tick`: put every open pull request that passes the landing rule
//! (D-7658) into the GitHub merge queue. It acts only with `PG_LAND_QUEUE_MODE=act`; every
//! other value, and none, is the shadow. It removes no queue entry and reruns nothing.
mod collect;
mod git;
pub(crate) mod judge;
pub(crate) mod state;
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
use state::{Receipts, Sent};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const USAGE: &str =
    "usage: plangraph land-queue tick   (PG_LAND_QUEUE_MODE=act queues; else shadow)";
/// All GitHub reads of one tick share this limit.
const READ_LIMIT: Duration = Duration::from_secs(120);
/// How `queue-admit` begins the answer of a deployment guard that refuses.
const REFUSED: &str = "queue admission refused";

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
    pub python: &'a dyn Fn() -> Command,
    /// Sources that failed before the tick could start.
    pub unread: Vec<String>,
}

/// What a tick reads and writes outside the checkout and its own files.
pub(crate) struct World<'a> {
    pub gh: &'a mut dyn Github,
    pub main: &'a mut dyn FnMut() -> Answer,
    pub items: &'a mut dyn FnMut() -> Result<BTreeSet<String>, String>,
    pub admit: &'a mut Admit<'a>,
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
    let record = json!({"at": ctx.now, "mode": if ctx.act { "act" } else { "shadow" },
        "unreadable": unread, "pulls": pulls});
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
    let candidates = match collect::candidates(ctx, world, &sources) {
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
    let mut stopped = false;
    for candidate in &candidates {
        let in_queue = sources.queue.contains(&candidate.number);
        let entry = match &candidate.facts {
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
                    sent_before: sources.receipts.sent(candidate.number, &candidate.head),
                    queued_code: queued_code.len()
                        - usize::from(queued_code.contains(&candidate.number)),
                };
                let refusals = judge::judge(&candidate.listed, facts, place, &sources.known);
                let mut entry = Entry {
                    refusals,
                    queued: false,
                    detail: None,
                };
                // A queued head needs no send; the shadow still asks about it.
                if entry.refusals.is_empty() && !(ctx.act && in_queue) && !stopped {
                    let sent = send(ctx, world, &mut sources, candidate, &mut entry, unread);
                    stopped = sent.stop;
                    if sent.counts && !facts.spec_only {
                        queued_code.insert(candidate.number);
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
        rows.push(row);
    }
}

/// What a send changes for the heads after it.
struct Outcome {
    /// The head holds a place of the cap.
    counts: bool,
    /// The receipts cannot be written: send nothing further.
    stop: bool,
}

/// Pass one fit head to queue admission, with its receipt around the mutation in mode `act`.
fn send(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    sources: &mut collect::Sources,
    candidate: &collect::Candidate,
    entry: &mut Entry,
    unread: &mut Vec<String>,
) -> Outcome {
    let (number, head) = (candidate.number, candidate.head.as_str());
    let receipts: &mut Receipts = &mut sources.receipts;
    let failed = |unread: &mut Vec<String>, error: String| {
        eprintln!("land-queue: unreadable queued-json: {error}");
        unread.push("queued-json".into());
    };
    if ctx.act {
        if let Err(error) = receipts.set(number, head, ctx.now, Sent::Checking) {
            failed(unread, error);
            return Outcome {
                counts: false,
                stop: true,
            };
        }
    }
    let mut args: Vec<String> = [
        "--repo",
        &ctx.repo.to_string_lossy(),
        "--pr",
        &number.to_string(),
        "--head",
        head,
        "--base",
        &sources.main.tip,
    ]
    .map(str::to_owned)
    .to_vec();
    args.extend(ctx.act.then(|| "--apply".to_owned()));
    let (mut sending, mut unwritten) = (false, None);
    let answer = (world.admit)(&args, &mut || {
        if let Err(error) = receipts.set(number, head, ctx.now, Sent::Sent) {
            unwritten = Some(error.clone());
            return Err(error);
        }
        sending = true;
        Ok(())
    });
    let mut stop = false;
    if let Some(error) = unwritten {
        // The hook refused: nothing was sent, and no later head can be recorded either.
        failed(unread, error);
        return Outcome {
            counts: false,
            stop: true,
        };
    }
    match answer {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            entry.queued = true;
            // Also a head that admission found queued already is one the program tried.
            if ctx.act {
                if let Err(error) = receipts.set(number, head, ctx.now, Sent::Sent) {
                    failed(unread, error);
                    stop = true;
                }
            }
        }
        Err(error) if error.starts_with(REFUSED) => {
            entry.refusals.push("deploy");
            entry.detail = Some(error);
        }
        Err(error) => {
            eprintln!(
                "land-queue: enqueue #{number}: {}",
                public(&error, ctx.home)
            );
            unread.push("enqueue".into());
            entry.detail = Some(error);
        }
    }
    Outcome {
        counts: entry.queued || sending,
        stop,
    }
}

/// The keys of every item the Keeper holds.
fn keeper_items(env: &BTreeMap<String, String>) -> Result<BTreeSet<String>, String> {
    let snapshot = SlowKeeper {
        env,
        max_time_secs: 20,
    }
    .call("snapshot?fmt=json&fields=state&blocks=items", None)?;
    snapshot["items"]
        .as_array()
        .ok_or("keeper snapshot missing items")?
        .iter()
        .map(|item| {
            item["key"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "keeper item without a key".into())
        })
        .collect()
}

/// Run one tick against GitHub, the Keeper and the checkout in the working directory.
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
            items: &mut || keeper_items(env),
            admit: &mut |args, hook| queue_admit::run_hooked(home, args, hook),
        },
    )?;
    let Some(record) = record else {
        println!("land-queue: another tick is running");
        return Ok(0);
    };
    for row in record["pulls"].as_array().into_iter().flatten() {
        let state = match (row["queued"] == true, ctx.act) {
            _ if row["in_queue"] == true => "in queue",
            (true, true) => "queued",
            (true, false) => "would queue",
            (false, _) => "waits",
        };
        println!("#{} {state} {}", row["pr"], row["refusals"]);
    }
    println!("unreadable: {}", record["unreadable"]);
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
