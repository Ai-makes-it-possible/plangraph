//! A host whose release installation keeps failing while main moves on.
use super::{repo::checkout, Context, Observation, Severity, Signal};
use crate::host_sync::release::stamp_path;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

pub(in crate::oversight) const ID: &str = "host-sync.lagging";
const UNIT: &str = "plangraph-host-sync.service";
/// The last good installation is older than this while main is newer.
const STALE: i64 = 3600;
/// This many runs in a row failed; fewer stay quiet.
const FAILED_RUNS: usize = 3;
/// The journal is read this far back; enough for three runs of a ten-minute timer many times over.
const LOOKBACK: &str = "--since=-12h";
const REMOTE_LIMIT: Duration = Duration::from_secs(30);
const REFUSAL_CHARS: usize = 400;

/// One finished run of the installation unit.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Run {
    pub at: i64,
    /// The refusal line of a failed run; `None` for a successful one.
    pub failed: Option<String>,
}

/// The release this host last installed and when.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Good {
    pub head: String,
    pub at: i64,
}

/// Runs in the order of the journal, from its lines: a refusal line belongs to the failure that
/// follows it, and a successful end of the unit is a successful run.
pub(super) fn runs(journal: &str) -> Vec<Run> {
    let mut found = Vec::new();
    let mut refusal: Option<String> = None;
    for line in journal.lines() {
        let Some((stamp, rest)) = line.split_once(' ') else {
            continue;
        };
        let Some(at) = stamp.split('.').next().and_then(|s| s.parse::<i64>().ok()) else {
            continue;
        };
        if let Some((_, text)) = rest.split_once(": FAIL host-sync ") {
            // The line names host and head first; the reason follows.
            let text = text.trim();
            refusal = Some(text.splitn(3, ' ').nth(2).unwrap_or(text).to_owned());
        } else if rest.contains(&format!("{UNIT}: Failed with result")) {
            let cause = refusal.take().unwrap_or_else(|| "no refusal line".into());
            found.push(Run {
                at,
                failed: Some(cause),
            });
        } else if rest.contains(&format!("{UNIT}: Deactivated successfully")) {
            refusal = None;
            found.push(Run { at, failed: None });
        }
    }
    found.sort_by_key(|run| run.at);
    found
}

/// What a host that lags shows: the refusal of its newest failed run.
#[derive(Debug, PartialEq)]
pub(super) struct Lag {
    pub refusal: String,
}

/// The host lags when its last good installation is older than an hour while main is another
/// head and each of the last three runs failed. One failed run, or any success among the last
/// three, is quiet.
pub(super) fn lag(runs: &[Run], good: Option<&Good>, main: &str, now: i64) -> Option<Lag> {
    let recent = &runs[runs.len().saturating_sub(FAILED_RUNS)..];
    if recent.len() < FAILED_RUNS || recent.iter().any(|run| run.failed.is_none()) {
        return None;
    }
    let behind = good.is_none_or(|good| good.head != main && now - good.at > STALE);
    behind.then(|| Lag {
        refusal: recent
            .last()
            .and_then(|run| run.failed.clone())
            .unwrap_or_default(),
    })
}

/// The receipt that was written last speaks for the host; both profiles install into one place.
fn installed(ctx: &Context<'_>) -> Result<Option<Good>, String> {
    let state = ctx
        .env
        .get("XDG_STATE_HOME")
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| ctx.home.join(".local/state"), PathBuf::from)
        .join("plangraph");
    let mut newest: Option<Good> = None;
    for keeper in [true, false] {
        let path = stamp_path(&state, keeper).with_extension("json");
        let Some(meta) = ctx.probe.stat(&path)? else {
            continue;
        };
        let Some(bytes) = ctx.probe.read_file(&path)? else {
            continue;
        };
        let receipt: Value =
            serde_json::from_slice(&bytes).map_err(|_| "release receipt unreadable")?;
        let head = receipt["activated_head"]
            .as_str()
            .or_else(|| receipt["build_head"].as_str());
        if let Some(head) = head.filter(|_| newest.as_ref().is_none_or(|n| meta.modified > n.at)) {
            newest = Some(Good {
                head: head.to_owned(),
                at: meta.modified,
            });
        }
    }
    Ok(newest)
}

/// Main of the remote, asked for directly: a tracking ref is only as new as its last fetch.
fn main_head(ctx: &Context<'_>) -> Result<String, String> {
    let repo = checkout(ctx);
    let repo = repo.to_string_lossy();
    let args = [
        "-C",
        &repo,
        "ls-remote",
        "--exit-code",
        "origin",
        "refs/heads/main",
    ];
    let output = ctx
        .probe
        .run_within("git", &args, REMOTE_LIMIT)
        .map_err(|_| "main of the remote unreadable".to_owned())?;
    let listing = output.stdout.split_whitespace().next();
    listing
        .filter(|_| output.code == Some(0))
        .map(str::to_owned)
        .ok_or_else(|| "main of the remote unreadable".into())
}

fn blind(reason: String) -> Observation {
    Observation {
        signals: vec![],
        data: Value::Null,
        complete: false,
        blind: Some(reason),
    }
}

pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    // Whatever cannot be read is blind, never a host that is fine.
    let journal = match ctx.probe.run_within(
        "journalctl",
        &[
            "--user",
            "-u",
            UNIT,
            LOOKBACK,
            "--output=short-unix",
            "--no-pager",
        ],
        REMOTE_LIMIT,
    ) {
        Ok(output) if output.code == Some(0) => output.stdout,
        Ok(_) | Err(_) => return Ok(blind(format!("{UNIT} journal unreadable"))),
    };
    let runs = runs(&journal);
    let good = match installed(ctx) {
        Ok(good) => good,
        Err(error) => return Ok(blind(error)),
    };
    let main = match main_head(ctx) {
        Ok(main) => main,
        Err(error) => return Ok(blind(error)),
    };
    let mut signals = Vec::new();
    if let Some(lag) = lag(&runs, good.as_ref(), &main, ctx.now) {
        let short = |head: &str| head.chars().take(12).collect::<String>();
        let last = good
            .as_ref()
            .map_or("none".into(), |good| short(&good.head));
        let mut signal = Signal::new(
            ctx.host,
            Severity::Urgent,
            &format!(
                "host sync failed its last {FAILED_RUNS} runs; last good {last}, main {}: {}",
                short(&main),
                lag.refusal
            ),
        );
        signal.evidence = json!({
            "host": ctx.host,
            "last_good": good.as_ref().map(|good| good.head.clone()),
            "last_good_at": good.as_ref().map(|good| good.at),
            "main": main,
            "refusal": super::super::finding::one_line(&lag.refusal, REFUSAL_CHARS),
        });
        signals.push(signal);
    }
    Ok(Observation {
        signals,
        data: Value::Null,
        complete: true,
        blind: None,
    })
}

#[cfg(test)]
#[path = "host_sync_lag_tests.rs"]
mod tests;
