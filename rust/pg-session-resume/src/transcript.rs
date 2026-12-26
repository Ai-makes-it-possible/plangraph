//! Claim receipts are complete user-role JSONL events from the original transcript.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const MAX_FRAME_BYTES: u64 = 1024 * 1024;

/// The file and line boundary observed immediately before the claim.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Transcript {
    path: PathBuf,
    device: u64,
    inode: u64,
    boundary: bool,
}

impl Transcript {
    /// Bind the next receipt to the same file and its current end offset.
    #[cfg(unix)]
    pub fn capture(path: &Path) -> io::Result<(Self, u64)> {
        use std::os::unix::fs::MetadataExt;
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a transcript file",
            ));
        }
        let offset = meta.len();
        let boundary = if offset == 0 {
            true
        } else {
            file.seek(SeekFrom::Start(offset - 1))?;
            let mut last = [0];
            file.read_exact(&mut last)?;
            last[0] == b'\n'
        };
        Ok((
            Self {
                path: path.to_owned(),
                device: meta.dev(),
                inode: meta.ino(),
                boundary,
            },
            offset,
        ))
    }

    /// Read complete frames strictly after the saved offset in the same append-only file.
    #[cfg(unix)]
    pub fn has_receipt(&self, offset: u64, prompt: &str) -> io::Result<bool> {
        use std::os::unix::fs::MetadataExt;
        let mut file = File::open(&self.path)?;
        let meta = file.metadata()?;
        if self.device != meta.dev() || self.inode != meta.ino() || meta.len() < offset {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "transcript replaced or truncated",
            ));
        }
        file.seek(SeekFrom::Start(offset))?;
        let mut reader = BufReader::new(file);
        if !self.boundary {
            reader.skip_until(b'\n')?;
        }
        let mut frame = Vec::new();
        loop {
            frame.clear();
            let read = reader
                .by_ref()
                .take(MAX_FRAME_BYTES)
                .read_until(b'\n', &mut frame)?;
            if read == 0 {
                return Ok(false);
            }
            if !frame.ends_with(b"\n") {
                if read as u64 == MAX_FRAME_BYTES {
                    reader.skip_until(b'\n')?;
                }
                continue;
            }
            if user_frame(&frame, prompt) {
                return Ok(true);
            }
        }
    }

    /// Refuse transcript acknowledgement where stable file identity is unavailable.
    #[cfg(not(unix))]
    pub fn capture(_path: &Path) -> io::Result<(Self, u64)> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported transcript identity",
        ))
    }

    /// Refuse transcript acknowledgement where stable file identity is unavailable.
    #[cfg(not(unix))]
    pub fn has_receipt(&self, _offset: u64, _prompt: &str) -> io::Result<bool> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported transcript identity",
        ))
    }
}

/// Compare the concatenated typed text parts to the whole prompt, including trailing bytes.
fn exact_content(content: &Value, prompt: &str) -> bool {
    if let Some(text) = content.as_str() {
        return text == prompt;
    }
    let Some(parts) = content.as_array() else {
        return false;
    };
    let mut remaining = prompt;
    for part in parts {
        let Some(text) = part["text"]
            .as_str()
            .filter(|_| matches!(part["type"].as_str(), Some("text" | "input_text")))
        else {
            return false;
        };
        let Some(rest) = remaining.strip_prefix(text) else {
            return false;
        };
        remaining = rest;
    }
    remaining.is_empty()
}

/// Decode the harness frame schemas and restrict receipts to user input.
pub fn user_frame(frame: &[u8], prompt: &str) -> bool {
    let Ok(event) = serde_json::from_slice::<Value>(frame) else {
        return false;
    };
    match event["type"].as_str() {
        Some("user") => {
            event["message"]["role"] == "user"
                && event["isMeta"] != true
                && !event["toolUseResult"].is_object()
                && exact_content(&event["message"]["content"], prompt)
        }
        Some("response_item") => {
            let message = &event["payload"];
            message["type"] == "message"
                && message["role"] == "user"
                && exact_content(&message["content"], prompt)
        }
        Some("event_msg") => {
            event["payload"]["type"] == "user_message" && event["payload"]["message"] == prompt
        }
        _ => false,
    }
}
