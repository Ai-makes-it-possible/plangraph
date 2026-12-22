//! A busy keeper or a running refresh is waited for, then skipped; three skips in a row fail.
use crate::feeder::{Env, KEEPER_TIMEOUT};
use std::{fs, path::Path, thread, time::Duration};

const SKIP_LIMIT: u32 = 3;
const RETRY_WAIT_SECS: u64 = 30;
const RUNNING: [&str; 3] = [
    super::REFRESH_STILL_RUNNING,
    "merge_index_running",
    "merge close pass already running",
];

/// Whether the failure only says that the keeper is occupied.
pub(super) fn busy(error: &str) -> bool {
    error.contains(KEEPER_TIMEOUT) || RUNNING.iter().any(|mark| error.contains(mark))
}

/// Retry once after a bounded wait; a timed-out request has already waited its full limit.
pub(super) fn retry<T>(
    env: &Env,
    mut pass: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    match pass() {
        Err(error) if busy(&error) && !error.contains(KEEPER_TIMEOUT) => {
            let seconds = env
                .get("PG_MERGE_CLOSE_BUSY_WAIT_SECS")
                .and_then(|value| value.parse().ok())
                .unwrap_or(RETRY_WAIT_SECS);
            thread::sleep(Duration::from_secs(seconds));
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
    let what = if reason.contains(KEEPER_TIMEOUT) {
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
