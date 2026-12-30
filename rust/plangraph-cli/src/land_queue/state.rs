//! The tick's files: the receipts of heads it tried, the last tick and the shadow log.
pub(crate) use self::EnqueueState as Sent;
use pg_worker_core::run::record_file;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};

/// The folder of the tick's files below a home.
pub(crate) fn dir(home: &Path) -> PathBuf {
    run_state(home).join("land-queue")
}

pub(super) fn run_state(home: &Path) -> PathBuf {
    home.join(".local/state/plangraph")
}

/// How far the enqueue of one head got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EnqueueState {
    /// Nothing was sent: the next tick starts again.
    Checking,
    /// The mutation may have reached GitHub.
    Sent,
    /// Explicit operator reset for the PR and head on this row.
    Reset,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Receipt {
    pub pr: u64,
    pub head: String,
    pub at: i64,
    pub state: Sent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<ObservedGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ObservedGroup {
    writer_run: String,
    commit: String,
}

/// The receipts in `queued.json`; a missing file is empty, a damaged one is an error.
pub(crate) struct Receipts {
    path: PathBuf,
    rows: Vec<Receipt>,
}

impl Receipts {
    pub(crate) fn read(dir: &Path) -> Result<Self, String> {
        let path = dir.join("queued.json");
        let rows = match record_file::open_record(&path) {
            Ok(file) => {
                serde_json::from_reader(file).map_err(|_| "queued.json cannot be parsed")?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(format!("queued.json: {}", error.kind())),
        };
        Ok(Self { path, rows })
    }

    /// Treat a missing row conservatively when a controller receipt survives.
    pub(crate) fn sent(&self, pr: u64, head: &str, prior: bool) -> bool {
        self.rows
            .iter()
            .filter(|row| row.pr == pr && row.head == head)
            .map(|row| row.state == Sent::Sent)
            .reduce(|a, b| a || b)
            .unwrap_or(prior)
    }

    /// Record a head's state and publish the file before the caller goes on.
    pub(crate) fn set(&mut self, pr: u64, head: &str, at: i64, state: Sent) -> Result<(), String> {
        self.save(Receipt {
            pr,
            head: head.to_owned(),
            at,
            state,
            group: None,
        })
    }

    /// Persist an observed group for the exact writer, PR and head.
    pub(super) fn observe(
        &mut self,
        pr: u64,
        head: &str,
        at: i64,
        run: &str,
        group: Option<&str>,
    ) -> Result<(), String> {
        let previous = self
            .rows
            .iter()
            .find(|row| row.pr == pr && row.head == head);
        let row = Receipt {
            pr,
            head: head.into(),
            at: previous.map_or(at, |row| row.at),
            state: Sent::Sent,
            group: group.map(|group| ObservedGroup {
                writer_run: run.into(),
                commit: group.into(),
            }),
        };
        if previous == Some(&row) {
            return Ok(());
        }
        self.save(row)
    }

    pub(super) fn observed(&self, pr: u64, head: &str, run: &str, group: &str) -> bool {
        self.rows.iter().any(|row| {
            row.pr == pr
                && row.head == head
                && row.state == Sent::Sent
                && row
                    .group
                    .as_ref()
                    .is_some_and(|observed| observed.writer_run == run && observed.commit == group)
        })
    }

    fn save(&mut self, row: Receipt) -> Result<(), String> {
        let mut rows = self.rows.clone();
        rows.retain(|old| old.pr != row.pr || old.head != row.head);
        rows.push(row);
        let bytes = serde_json::to_vec(&rows).map_err(|error| error.to_string())?;
        crate::atomic::write(&self.path, &bytes)
            .map_err(|error| format!("queued.json: {}", error.kind()))?;
        self.rows = rows;
        Ok(())
    }
}

/// Publish the tick as `last.json`; in the shadow also append it to `shadow.jsonl`.
pub(crate) fn publish(dir: &Path, tick: &Value, shadow: bool) -> Result<(), String> {
    let line = format!("{tick}\n");
    crate::atomic::write(&dir.join("last.json"), line.as_bytes())
        .map_err(|error| format!("last.json: {}", error.kind()))?;
    if shadow {
        append(&dir.join("shadow.jsonl"), &line)
            .map_err(|error| format!("shadow.jsonl: {}", error.kind()))?;
    }
    Ok(())
}

/// Append one whole line to a regular file, after closing a line that an earlier tick left torn.
pub(crate) fn append(path: &Path, line: &str) -> io::Result<()> {
    crate::atomic::regular(path)?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    if file.seek(io::SeekFrom::End(0))? > 0 {
        file.seek(io::SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            file.write_all(b"\n")?;
        }
    }
    file.write_all(line.as_bytes())?;
    file.sync_all()
}
