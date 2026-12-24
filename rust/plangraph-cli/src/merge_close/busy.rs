//! A running refresh or pass is waited for, then skipped; three skips in a row fail.
use crate::feeder::{Env, KEEPER_TIMEOUT, MERGE_INDEX_RUNNING};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

const SKIP_LIMIT: u32 = 3;
const RETRY_WAIT_SECS: u64 = 30;
/// The least time a second try must have left after the pause.
const RETRY_ROOM: Duration = Duration::from_secs(30);

/// Whether the keeper said that a refresh or pass is occupied, so nothing was applied.
pub(super) fn running(error: &str) -> bool {
    error == super::REFRESH_STILL_RUNNING
        || error == super::PASS_RUNNING
        || error.split_whitespace().next() == Some(MERGE_INDEX_RUNNING)
}

/// The skip counter of a scheduled unit; a hand run has no state directory and counts nothing.
pub(super) fn counter(env: &Env) -> Option<PathBuf> {
    env.get("STATE_DIRECTORY")
        .map(|directory| Path::new(directory).join("skipped-passes"))
}

/// Retry once after a bounded wait while the keeper is occupied. When `left`, the rest of the pass
/// budget, holds no pause and second try, the busy answer stands and the pass can still count it.
pub(super) fn retry<T>(
    env: &Env,
    left: impl Fn() -> Duration,
    mut pass: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    match pass() {
        Err(error) if running(&error) => {
            let seconds = env
                .get("PG_MERGE_CLOSE_BUSY_WAIT_SECS")
                .and_then(|value| value.parse().ok())
                .unwrap_or(RETRY_WAIT_SECS);
            let pause = Duration::from_secs(seconds);
            if left() < pause.saturating_add(RETRY_ROOM) {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A pause that would outlive the unit's time is not taken: the skip must still be counted.
    #[test]
    fn a_busy_answer_is_retried_only_inside_the_budget() {
        let env = Env::from([("PG_MERGE_CLOSE_BUSY_WAIT_SECS".into(), "1".into())]);
        for (left, tries) in [(400, 2), (31, 2), (30, 1), (0, 1)] {
            let mut calls = 0;
            let result: Result<(), String> = retry(
                &env,
                || Duration::from_secs(left),
                || {
                    calls += 1;
                    Err(super::super::PASS_RUNNING.into())
                },
            );
            assert_eq!(result, Err(super::super::PASS_RUNNING.into()));
            assert_eq!(calls, tries, "{left}");
        }
    }
}
