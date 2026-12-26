//! The on-disk findings format shared by the producer, reaper and launch wrapper.

use super::{parse_status, read_status, status_path};
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub type FindingsError = &'static str;
pub const MAX_ROUND: u64 = 9_999_999_999;
const MAX_PROMPT: u64 = 65_536;

/// Lane names are single, bounded ASCII path components.
pub fn valid_lane(lane: &str) -> bool {
    let mut bytes = lane.bytes();
    lane.len() <= 128
        && bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A canonical reviewed SHA, as written by the producer.
pub fn valid_head(head: &str) -> bool {
    head.len() == 40
        && head
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// The latest lane head, with distinct unreadable and invalid status diagnostics.
pub fn lane_head(dir: &Path, lane: &str) -> Result<String, FindingsError> {
    require_lane(lane)?;
    let text = read_status(&status_path(dir, lane), None).map_err(|_| "lane-status-unavailable")?;
    parse_status(lane, &text).head.ok_or("lane-head-invalid")
}

/// The stable inode shared by the producer and reaper.
pub(crate) fn findings_lock_path(dir: &Path, lane: &str) -> PathBuf {
    dir.join(format!("{lane}.findings.lock"))
}

/// One payload's canonical path. Callers validate the lane and round before writing.
pub(crate) fn findings_path(dir: &Path, lane: &str, round: u64, extension: &str) -> PathBuf {
    dir.join(format!("{lane}.findings.{round:010}.{extension}"))
}

/// The round of a complete canonical filename, including either orphaned partner.
fn findings_round(name: &str, prefix: &str) -> Option<u64> {
    let (digits, kind) = name.strip_prefix(prefix)?.split_once('.')?;
    if !matches!(kind, "head" | "txt")
        || digits.len() != 10
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    digits.parse::<u64>().ok().filter(|round| *round > 0)
}

/// Sorted unique reserved round numbers, including orphaned head and prompt files.
pub fn findings_rounds(dir: &Path, lane: &str) -> Result<Vec<u64>, FindingsError> {
    require_lane(lane)?;
    let prefix = format!("{lane}.findings.");
    let mut rounds = Vec::new();
    for entry in fs::read_dir(dir).map_err(|_| "findings-read-io")? {
        let entry = entry.map_err(|_| "findings-read-io")?;
        if let Some(round) = entry
            .file_name()
            .to_str()
            .and_then(|name| findings_round(name, &prefix))
        {
            rounds.push(round);
        }
    }
    rounds.sort_unstable();
    rounds.dedup();
    Ok(rounds)
}

/// Open only a regular file and read at most one byte beyond the limit.
fn read_regular(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// Read the exact UTF-8 prompt and enforce the same size and argv limits on both paths.
pub(crate) fn read_prompt(path: &Path) -> Result<Option<String>, FindingsError> {
    let Some(bytes) = read_regular(path, MAX_PROMPT).map_err(|_| "invalid-prompt-input")? else {
        return Ok(None);
    };
    if bytes.is_empty() {
        return Err("invalid-prompt-input");
    }
    if bytes.len() as u64 > MAX_PROMPT {
        return Err("prompt-too-large");
    }
    let prompt = String::from_utf8(bytes).map_err(|_| "invalid-prompt-encoding")?;
    if prompt.contains('\0') {
        return Err("prompt-contains-nul");
    }
    Ok(Some(prompt))
}

/// Read a complete pair only for the exact expected reviewed head.
pub fn read_findings_pair(
    dir: &Path,
    lane: &str,
    round: u64,
    expected_head: &str,
) -> Result<Option<String>, FindingsError> {
    require_lane(lane)?;
    if !valid_head(expected_head) {
        return Err("invalid-head");
    }
    if !(1..=MAX_ROUND).contains(&round) {
        return Err("invalid-round");
    }
    let prompt_path = findings_path(dir, lane, round, "txt");
    match prompt_path.symlink_metadata() {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("invalid-prompt-input"),
    }
    let sidecar = read_regular(&findings_path(dir, lane, round, "head"), 41)
        .map_err(|_| "no-reviewed-head")?;
    let Some(sidecar) = sidecar else {
        return Err("no-reviewed-head");
    };
    let head = std::str::from_utf8(&sidecar)
        .ok()
        .and_then(|s| s.strip_suffix('\n'))
        .filter(|s| valid_head(s))
        .ok_or("no-reviewed-head")?;
    if head != expected_head {
        return Err("head-mismatch");
    }
    read_prompt(&prompt_path)
}

/// Fail before deriving any path from an invalid lane.
pub(crate) fn require_lane(lane: &str) -> Result<(), FindingsError> {
    valid_lane(lane).then_some(()).ok_or("invalid-lane")
}
