//! Incremental counts of complete Claude compaction boundaries.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const SCAN_BYTES: u64 = 32 * 1024 * 1024;
const RECORD_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
struct Cursor {
    path: PathBuf,
    device: u64,
    inode: u64,
    offset: u64,
    count: u64,
}

impl Cursor {
    /// Start at zero on a different file or a shorter transcript.
    fn for_file(path: &Path, metadata: &std::fs::Metadata, previous: &str) -> io::Result<Self> {
        let path = path.canonicalize()?;
        #[cfg(unix)]
        let (device, inode) = {
            use std::os::unix::fs::MetadataExt;
            (metadata.dev(), metadata.ino())
        };
        #[cfg(not(unix))]
        let (device, inode) = (0, 0);
        let fresh = Self {
            path,
            device,
            inode,
            offset: 0,
            count: 0,
        };
        let saved = serde_json::from_str::<Self>(previous).ok().filter(|saved| {
            cfg!(unix)
                && saved.path == fresh.path
                && saved.device == device
                && saved.inode == inode
                && saved.offset <= metadata.len()
        });
        Ok(saved.unwrap_or(fresh))
    }
}

/// Count only complete validated rows, carrying a cursor over the append-only transcript.
fn count(path: &Path, previous: &str) -> io::Result<(Cursor, Option<&'static str>)> {
    let (mut file, metadata) = super::open_transcript(path)?;
    let mut cursor = Cursor::for_file(path, &metadata, previous)?;
    let stop = metadata.len();
    let mut reader = BufReader::new(&mut file);
    reader.seek(SeekFrom::Start(cursor.offset))?;
    let mut bytes = Vec::new();
    let until = cursor.offset.saturating_add(SCAN_BYTES);
    while cursor.offset < stop && cursor.offset < until {
        bytes.clear();
        let limit = (stop - cursor.offset).min(RECORD_BYTES + 1);
        reader.by_ref().take(limit).read_until(b'\n', &mut bytes)?;
        if bytes.len() as u64 > RECORD_BYTES {
            return Ok((cursor, Some("oversized transcript record")));
        }
        if !bytes.ends_with(b"\n") {
            return Ok((cursor, Some("incomplete transcript record")));
        }
        let Ok(record) = serde_json::from_slice::<Value>(&bytes) else {
            return Ok((cursor, Some("malformed transcript record")));
        };
        if !record.is_object() {
            return Ok((cursor, Some("malformed transcript record")));
        }
        if record["type"] == "system"
            && record["subtype"] == "compact_boundary"
            && record["isSidechain"] != true
        {
            cursor.count += 1;
        }
        cursor.offset += bytes.len() as u64;
    }
    let problem = if cursor.offset < stop {
        Some("transcript scan still in progress")
    } else {
        (stop == 0).then_some("empty transcript")
    };
    Ok((cursor, problem))
}

/// Report fill and compaction evidence independently, including failed or partial scans.
pub(super) fn execute(path: &Path, previous: &str, out: &mut dyn Write) -> Result<(), String> {
    let fill = super::transcript_fill(path)
        .and_then(|fill| u64::try_from(fill.min(i128::from(u64::MAX))).ok());
    let result = match count(path, previous) {
        Ok((cursor, problem)) => json!({
            "fill": fill, "count": problem.is_none().then_some(cursor.count),
            "count_error": problem, "cursor": cursor
        }),
        Err(error) => json!({"fill": fill, "count_error": error.to_string()}),
    };
    serde_json::to_writer(out, &result).map_err(|error| error.to_string())
}
