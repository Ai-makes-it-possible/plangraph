//! Bounded transcript usage reads for the Claude context guard.

use serde_json::Value;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

const TAIL_BYTES: u64 = 256 * 1024;
const FIELDS: [&str; 3] = [
    "input_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
];

/// The transcript of a session that was written last, in whichever project folder: a switch of
/// worktree moves it. Only the time of the file is read, never its text.
pub fn newest_transcript(config: &Path, session_id: &str) -> Option<(SystemTime, PathBuf)> {
    if session_id.is_empty()
        || !session_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return None;
    }
    fs::read_dir(config.join("projects"))
        .ok()?
        .flatten()
        .filter_map(|project| {
            let path = project.path().join(format!("{session_id}.jsonl"));
            let info = fs::symlink_metadata(&path).ok().filter(|m| m.is_file())?;
            Some((info.modified().ok()?, path))
        })
        .max()
}

/// Return the newest usable main-transcript fill from the bounded tail.
pub(crate) fn transcript_fill(path: &Path) -> Option<i128> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = options.open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    let size = metadata.len();
    let tail_len = size.min(TAIL_BYTES);
    let offset = size - tail_len;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(tail_len).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.split('\n');
    if offset > 0 {
        lines.next();
    }
    lines.rev().find_map(|line| {
        let record: Value = serde_json::from_str(line).ok()?;
        if record["type"] != "assistant" || record["isSidechain"] == true {
            return None;
        }
        let usage = record["message"]["usage"].as_object()?;
        FIELDS.iter().try_fold(0, |total, field| {
            let tokens = match usage.get(*field) {
                None => 0,
                Some(value) => value
                    .as_i64()
                    .map(i128::from)
                    .or_else(|| value.as_u64().map(i128::from))?,
            };
            Some(total + tokens)
        })
    })
}

/// Emit a JSON number or null for the hook's transcript query.
pub fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let [path] = args else {
        return Err("usage: pg-spawnd context-usage TRANSCRIPT".into());
    };
    serde_json::to_writer(out, &transcript_fill(Path::new(path))).map_err(|error| error.to_string())
}
