//! Operator attendance proof and the lease consumed by the fleet watchdog.

use chrono::{DateTime, Utc};
use pg_worker_core::run::{record_file::open_record, record_io::atomic_write_private};
use regex::Regex;
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::LazyLock,
};

const WINDOW_BYTES: u64 = 1024 * 1024;
static MACHINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:<\s*/?[a-z_:][\w:.-]*|SYSTEM NOTIFICATION)").unwrap());

/// Refresh the shared lease. Only a successful private write can suppress the guard.
pub(super) fn refresh(path: &Path, event: &Value, guard: &Value) -> bool {
    let window = guard
        .get("attended_window_s")
        .map_or(Some(1800), Value::as_u64)
        .filter(|&window| window > 0);
    let lease = event["transcript_path"]
        .as_str()
        .zip(window)
        .and_then(|(file, window)| until(Path::new(file), i64::try_from(window).ok()?));
    let Some(lease) = lease else {
        let _ = fs::remove_file(path);
        return false;
    };
    let document = json!({"until": lease});
    if super::read_json(path) == document {
        return true;
    }
    atomic_write_private(path, document.to_string().as_bytes()).is_ok()
}

/// Prove the launch user from a bounded head and the last operator turn from a bounded tail.
fn until(path: &Path, window: i64) -> Option<i64> {
    let mut file = open_record(path).ok()?;
    let size = file.metadata().ok()?.len();
    let mut head = Vec::new();
    (&mut file)
        .take(size.min(WINDOW_BYTES))
        .read_to_end(&mut head)
        .ok()?;
    let whole = size <= WINDOW_BYTES;
    let launch = rows(&head, 0).find_map(|item| match item {
        Some((offset, row)) if row["type"] == "user" => {
            Some(human(&row, &["typed", "queued", "sdk"]).then_some(offset))
        }
        Some(_) => None,
        None => Some(None),
    })??;
    let mut tail = Vec::new();
    let (bytes, start) = if whole {
        (head.as_slice(), 0)
    } else {
        let start = size - WINDOW_BYTES;
        file.seek(SeekFrom::Start(start - 1)).ok()?;
        file.take(WINDOW_BYTES + 1).read_to_end(&mut tail).ok()?;
        let first = tail.iter().position(|&byte| byte == b'\n')? + 1;
        (&tail[first..], start - 1 + first as u64)
    };
    let now = Utc::now().timestamp();
    let mut last = None;
    for item in rows(bytes, start) {
        let (offset, row) = item?;
        if offset == launch || row["type"] != "user" || !human(&row, &["typed", "queued"]) {
            continue;
        }
        let stamp = DateTime::parse_from_rfc3339(row["timestamp"].as_str()?)
            .ok()?
            .timestamp();
        if stamp > now {
            return None;
        }
        last = Some(stamp);
    }
    last?.checked_add(window).filter(|&expires| expires > now)
}

/// Decode complete object rows and retain their original offsets.
fn rows(bytes: &[u8], mut offset: u64) -> impl Iterator<Item = Option<(u64, Value)>> + '_ {
    bytes
        .split_inclusive(|&byte| byte == b'\n')
        .take_while(|line| line.ends_with(b"\n"))
        .map(move |line| {
            let start = offset;
            offset += line.len() as u64;
            let row = serde_json::from_slice::<Value>(line).ok()?;
            row.is_object().then_some((start, row))
        })
}

/// Require explicit human provenance and text rather than machine-generated messages.
fn human(row: &Value, sources: &[&str]) -> bool {
    if !row["promptSource"]
        .as_str()
        .is_some_and(|source| sources.contains(&source))
        || row["turnOrigin"] != "human"
        || row["origin"]["kind"] != "human"
        || !off(&row["isMeta"])
        || !off(&row["isSidechain"])
        || row["message"]["role"] != "user"
    {
        return false;
    }
    let content = &row["message"]["content"];
    let parts = content.as_array().and_then(|blocks| {
        blocks
            .iter()
            .map(|block| {
                (block["type"] == "text").then_some(())?;
                block["text"].as_str()
            })
            .collect::<Option<Vec<_>>>()
            .map(|parts| parts.join("\n"))
    });
    content.as_str().or(parts.as_deref()).is_some_and(|text| {
        let text = text.trim_start();
        !text.is_empty() && !MACHINE.is_match(text)
    })
}

/// Absent or false flags admit a human row; unfamiliar values cannot prove attendance.
fn off(flag: &Value) -> bool {
    flag.is_null() || flag == false
}
