//! The only allocator and publisher of numbered findings pairs.

use crate::contract::{
    findings_lock_path, findings_path, findings_rounds, lane_head, read_prompt, require_lane,
    valid_head, FindingsError, MAX_ROUND,
};
use crate::lock::{Lock, LockError};
use crate::record::write_private;
use std::fs::File;
use std::path::Path;
use std::time::{Duration, Instant};

/// Acquire one lane lock, retrying only known contention up to the supplied limit.
pub(crate) fn lane_lock(dir: &Path, lane: &str, wait: Duration) -> Result<Lock, FindingsError> {
    let path = findings_lock_path(dir, lane);
    let deadline = Instant::now() + wait;
    loop {
        match Lock::try_acquire(&path) {
            Ok(lock) => return Ok(lock),
            Err(LockError::Io) => return Err("findings-lock-io"),
            Err(LockError::Busy) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err("findings-lock-busy");
                }
                std::thread::sleep(left.min(Duration::from_millis(25)));
            }
        }
    }
}

/// Publish the sidecar durably before the prompt becomes visible.
pub fn deliver(dir: &Path, lane: &str, head: &str, input: &Path) -> Result<u64, FindingsError> {
    require_lane(lane)?;
    if !valid_head(head) {
        return Err("invalid-head");
    }
    let prompt = read_prompt(input)?.ok_or("invalid-prompt-input")?;
    let _lock = lane_lock(dir, lane, Duration::from_secs(2))?;
    if lane_head(dir, lane)? != head {
        return Err("lane-head-mismatch");
    }
    let round = findings_rounds(dir, lane)
        .map_err(|_| "findings-publish-io")?
        .last()
        .copied()
        .unwrap_or(0)
        + 1;
    if round > MAX_ROUND {
        return Err("findings-round-exhausted");
    }
    let directory = File::open(dir).map_err(|_| "findings-publish-io")?;
    for (ext, bytes) in [
        ("head", format!("{head}\n").into_bytes()),
        ("txt", prompt.into_bytes()),
    ] {
        write_private(&findings_path(dir, lane, round, ext), &bytes)
            .and_then(|()| directory.sync_all())
            .map_err(|_| "findings-publish-io")?;
    }
    Ok(round)
}
