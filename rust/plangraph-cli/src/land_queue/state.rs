//! The tick's files: the receipts of heads it tried, the last tick and the shadow log.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// The folder of the tick's files below a home.
pub(crate) fn dir(home: &Path) -> PathBuf {
    home.join(".local/state/plangraph/land-queue")
}

/// How far the enqueue of one head got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Sent {
    /// Nothing was sent: the next tick starts again.
    Checking,
    /// The mutation may have reached GitHub.
    Sent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Receipt {
    pub pr: u64,
    pub head: String,
    pub at: i64,
    pub state: Sent,
}

/// The receipts in `queued.json`; a missing file is empty, a damaged one is an error.
pub(crate) struct Receipts {
    path: PathBuf,
    rows: Vec<Receipt>,
}

impl Receipts {
    pub(crate) fn read(dir: &Path) -> Result<Self, String> {
        let path = dir.join("queued.json");
        let rows = match fs::read(&path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| "queued.json cannot be parsed")?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(format!("queued.json: {}", error.kind())),
        };
        Ok(Self { path, rows })
    }

    /// Whether an enqueue of this head may have reached GitHub.
    pub(crate) fn sent(&self, pr: u64, head: &str) -> bool {
        self.rows
            .iter()
            .any(|row| row.pr == pr && row.head == head && row.state == Sent::Sent)
    }

    /// Record a head's state and publish the file before the caller goes on.
    pub(crate) fn set(&mut self, pr: u64, head: &str, at: i64, state: Sent) -> Result<(), String> {
        self.rows.retain(|row| row.pr != pr || row.head != head);
        self.rows.push(Receipt {
            pr,
            head: head.to_owned(),
            at,
            state,
        });
        let bytes = serde_json::to_vec(&self.rows).map_err(|error| error.to_string())?;
        crate::atomic::write(&self.path, &bytes)
            .map_err(|error| format!("queued.json: {}", error.kind()))
    }
}

/// Publish the tick as `last.json`; in the shadow also append it to `shadow.jsonl`.
pub(crate) fn publish(dir: &Path, tick: &Value, shadow: bool) -> Result<(), String> {
    let line = format!("{tick}\n");
    crate::atomic::write(&dir.join("last.json"), line.as_bytes())
        .map_err(|error| format!("last.json: {}", error.kind()))?;
    if shadow {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("shadow.jsonl"))
            .and_then(|mut file| file.write_all(line.as_bytes()))
            .map_err(|error| format!("shadow.jsonl: {}", error.kind()))?;
    }
    Ok(())
}
