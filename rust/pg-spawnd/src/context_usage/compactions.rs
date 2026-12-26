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
    #[serde(default)]
    malformed: u64,
    #[serde(default)]
    oversized: u64,
    #[serde(default)]
    discarding: bool,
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
            malformed: 0,
            oversized: 0,
            discarding: false,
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

    /// Record a complete row, keeping malformed data from blocking later evidence.
    fn complete(&mut self, bytes: &[u8]) {
        let Ok(record) = serde_json::from_slice::<Value>(bytes) else {
            self.malformed = self.malformed.saturating_add(1);
            return;
        };
        if !record.is_object() {
            self.malformed = self.malformed.saturating_add(1);
        } else if record["type"] == "system"
            && record["subtype"] == "compact_boundary"
            && record["isSidechain"] != true
        {
            self.count = self.count.saturating_add(1);
        }
    }
}

/// Drain through the next newline without allocating or reading past the scan budget.
fn discard(reader: &mut impl BufRead, budget: u64) -> io::Result<(u64, bool)> {
    let mut input = reader.take(budget);
    loop {
        let chunk = input.fill_buf()?;
        if chunk.is_empty() {
            return Ok((budget - input.limit(), false));
        }
        let newline = chunk.iter().position(|&byte| byte == b'\n');
        let consumed = newline.map_or(chunk.len(), |index| index + 1);
        input.consume(consumed);
        if newline.is_some() {
            return Ok((budget - input.limit(), true));
        }
    }
}

/// Count validated rows within the scan budget and persist progress through oversized rows.
fn count(path: &Path, previous: &str) -> io::Result<(Cursor, Option<&'static str>)> {
    let (mut file, metadata) = super::open_transcript(path)?;
    let mut cursor = Cursor::for_file(path, &metadata, previous)?;
    let stop = metadata.len();
    let mut reader = BufReader::new(&mut file);
    reader.seek(SeekFrom::Start(cursor.offset))?;
    let mut bytes = Vec::new();
    let until = stop.min(cursor.offset.saturating_add(SCAN_BYTES));
    while cursor.offset < until {
        let available = until - cursor.offset;
        if cursor.discarding {
            let (consumed, complete) = discard(&mut reader, available)?;
            cursor.offset += consumed;
            cursor.discarding = !complete;
            if consumed < available && !complete {
                return Ok((cursor, Some("incomplete transcript record")));
            }
            continue;
        }
        bytes.clear();
        let limit = available.min(RECORD_BYTES + 1);
        reader.by_ref().take(limit).read_until(b'\n', &mut bytes)?;
        let consumed = bytes.len() as u64;
        if consumed > RECORD_BYTES {
            cursor.oversized = cursor.oversized.saturating_add(1);
            cursor.discarding = !bytes.ends_with(b"\n");
            cursor.offset += consumed;
            continue;
        }
        if !bytes.ends_with(b"\n") {
            let problem = if until < stop && consumed == available {
                "transcript scan still in progress"
            } else {
                "incomplete transcript record"
            };
            return Ok((cursor, Some(problem)));
        }
        cursor.complete(&bytes);
        cursor.offset += consumed;
    }
    let problem = if cursor.offset < stop {
        Some("transcript scan still in progress")
    } else if cursor.discarding {
        Some("incomplete transcript record")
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
        Ok((cursor, problem)) => {
            let gap = (cursor.malformed > 0 || cursor.oversized > 0).then(|| {
                format!(
                    "skipped {} malformed and {} oversized transcript rows",
                    cursor.malformed, cursor.oversized
                )
            });
            json!({
                "fill": fill, "count": problem.is_none().then_some(cursor.count),
                "count_lower_bound": cursor.count, "count_error": problem,
                "count_gap": gap, "cursor": cursor
            })
        }
        Err(error) => json!({"fill": fill, "count_error": error.to_string()}),
    };
    serde_json::to_writer(out, &result).map_err(|error| error.to_string())
}
