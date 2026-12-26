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
    deliver_with_sync(dir, lane, head, input, File::sync_all)
}

/// Give both publication steps the same directory durability barrier.
fn deliver_with_sync(
    dir: &Path,
    lane: &str,
    head: &str,
    input: &Path,
    mut sync: impl FnMut(&File) -> std::io::Result<()>,
) -> Result<u64, FindingsError> {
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
            .and_then(|()| sync(&directory))
            .map_err(|_| "findings-publish-io")?;
    }
    Ok(round)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The producer must finish the head sync before exposing any prompt bytes.
    #[test]
    fn publication_syncs_head_before_prompt_and_syncs_both_entries() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let head = "0123456789abcdef0123456789abcdef01234567";
        let input = dir.join("review");
        std::fs::write(dir.join("lane.status"), format!("HEAD: {head}\n")).unwrap();
        std::fs::write(&input, "Fix the bug.\n").unwrap();
        let mut seen = Vec::new();
        assert_eq!(
            deliver_with_sync(dir, "lane", head, &input, |directory| {
                assert_eq!(
                    std::fs::read_to_string(findings_path(dir, "lane", 1, "head"))?,
                    format!("{head}\n")
                );
                let prompt = std::fs::read_to_string(findings_path(dir, "lane", 1, "txt")).ok();
                seen.push(prompt);
                directory.sync_all()
            }),
            Ok(1)
        );
        assert_eq!(seen, [None, Some("Fix the bug.\n".into())]);
    }

    /// A failed first sync leaves only the head, so no reader sees a usable pair.
    #[test]
    fn failed_head_sync_prevents_prompt_publication() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let head = "0123456789abcdef0123456789abcdef01234567";
        let input = dir.join("review");
        std::fs::write(dir.join("lane.status"), format!("HEAD: {head}\n")).unwrap();
        std::fs::write(&input, "Fix the bug.\n").unwrap();
        let result = deliver_with_sync(dir, "lane", head, &input, |_| {
            Err(std::io::Error::other("fixture sync error"))
        });
        assert_eq!(result, Err("findings-publish-io"));
        assert!(findings_path(dir, "lane", 1, "head").is_file());
        assert!(!findings_path(dir, "lane", 1, "txt").exists());
    }

    /// A failed rename removes the temp entry that would otherwise survive under this round.
    #[test]
    fn failed_publish_cleans_its_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = findings_path(dir.path(), "lane", 1, "head");
        std::fs::create_dir(&path).unwrap();
        assert!(write_private(&path, b"fixture").is_err());
        assert!(!path.with_extension("head.tmp").exists());
    }
}
