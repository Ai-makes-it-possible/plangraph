//! A pass that a busy Keeper took is a skip, and a scheduled unit fails on the third in a row.
//! `preflight` and `refresh` wait for a running refresh; `retry` covers the refusals they do not
//! see: another pass holding the lock and a busy merge index.
use crate::feeder::{Env, KEEPER_TIMEOUT, MERGE_INDEX_RUNNING};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const SKIP_LIMIT: u32 = 3;
const RETRY_WAIT_SECS: u64 = 30;

/// Whether the keeper said that a pass or its merge index is occupied, so nothing was applied.
pub(super) fn running(error: &str) -> bool {
    error == super::PASS_RUNNING || error.split_whitespace().next() == Some(MERGE_INDEX_RUNNING)
}

/// The skip counter of a scheduled unit; a hand run has no state directory and counts nothing.
pub(super) fn counter(env: &Env) -> Option<PathBuf> {
    env.get("STATE_DIRECTORY")
        .map(|directory| Path::new(directory).join("skipped-passes"))
}

/// Retry once after a bounded wait while the keeper is occupied. A pass with an `end` retries
/// only with as long again as that wait left for the request; else the refusal stands.
pub(super) fn retry<T>(
    env: &Env,
    end: Option<Instant>,
    mut pass: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    match pass() {
        Err(error) if running(&error) => {
            let seconds = env
                .get("PG_MERGE_CLOSE_BUSY_WAIT_SECS")
                .and_then(|value| value.parse().ok())
                .unwrap_or(RETRY_WAIT_SECS);
            let pause = Duration::from_secs(seconds);
            let left = end.map(|end| end.saturating_duration_since(Instant::now()));
            if left.is_some_and(|left| left <= pause.saturating_mul(2)) {
                return Err(error);
            }
            thread::sleep(pause);
            pass()
        }
        result => result,
    }
}

/// Count a skipped pass and return its exit code; without a counter it stays a failure.
pub(super) fn skip(command: &str, counter: Option<&Path>, reason: &str) -> i32 {
    let Some(path) = counter else {
        eprintln!("{command}: {reason}");
        return 1;
    };
    let count = fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(0)
        .saturating_add(1);
    if let Err(error) =
        pg_worker_core::run::record_io::atomic_write_private(path, count.to_string().as_bytes())
    {
        eprintln!("{command}: {reason}; cannot count the skip: {error}");
        return 1;
    }
    if count >= SKIP_LIMIT {
        eprintln!("{command}: {count} passes skipped in a row: {reason}");
        return 1;
    }
    let what = if reason == KEEPER_TIMEOUT {
        "keeper busy"
    } else {
        "refresh running"
    };
    eprintln!("skip: {what} count={count}/{SKIP_LIMIT}: {reason}");
    0
}

/// A completed pass starts the count over.
pub(super) fn ran(counter: Option<&Path>) {
    if let Some(path) = counter {
        let _ = fs::remove_file(path);
    }
}
