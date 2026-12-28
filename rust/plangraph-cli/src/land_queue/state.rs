//! The tick's files: the receipts of heads it tried, the last tick and the shadow log.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::{self, Read, Seek, Write},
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_group: Option<String>,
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
        self.sent_at(pr, head).is_some()
    }

    pub(super) fn sent_at(&self, pr: u64, head: &str) -> Option<i64> {
        self.rows
            .iter()
            .find(|row| row.pr == pr && row.head == head && row.state == Sent::Sent)
            .map(|row| row.at)
    }

    /// Read the last GitHub merge group observed for this exact pull request head.
    pub(crate) fn merge_group(&self, pr: u64, head: &str) -> Option<&str> {
        self.rows
            .iter()
            .find(|row| row.pr == pr && row.head == head)?
            .merge_group
            .as_deref()
    }

    /// Remember the merge group even after GitHub removes the head from the queue.
    pub(crate) fn observe_group(
        &mut self,
        pr: u64,
        head: &str,
        at: i64,
        group: &str,
    ) -> Result<(), String> {
        if self.merge_group(pr, head) == Some(group) {
            return Ok(());
        }
        self.update(
            pr,
            head,
            self.sent_at(pr, head).unwrap_or(at),
            Sent::Sent,
            Some(group.into()),
        )
    }

    /// Record a head's state and publish the file before the caller goes on.
    pub(crate) fn set(&mut self, pr: u64, head: &str, at: i64, state: Sent) -> Result<(), String> {
        self.update(
            pr,
            head,
            at,
            state,
            self.merge_group(pr, head).map(str::to_owned),
        )
    }

    fn update(
        &mut self,
        pr: u64,
        head: &str,
        at: i64,
        state: Sent,
        merge_group: Option<String>,
    ) -> Result<(), String> {
        let mut rows = self.rows.clone();
        rows.retain(|row| row.pr != pr || row.head != head);
        rows.push(Receipt {
            pr,
            head: head.to_owned(),
            at,
            state,
            merge_group,
        });
        let bytes = serde_json::to_vec(&rows).map_err(|error| error.to_string())?;
        crate::atomic::write(&self.path, &bytes)
            .map_err(|error| format!("queued.json: {}", error.kind()))?;
        self.rows = rows;
        Ok(())
    }
}

/// Publish live observations to last.json and append preview decisions to shadow.jsonl.
pub(crate) fn publish(dir: &Path, tick: &Value, shadow: Option<&Value>) -> Result<(), String> {
    if tick["mode"] == "act" {
        let line = format!("{tick}\n");
        crate::atomic::write(&dir.join(LIVE_TICK), line.as_bytes())
            .map_err(|error| format!("last.json: {}", error.kind()))?;
    }
    if let Some(report) = shadow {
        append(&dir.join(SHADOW_TICKS), &format!("{report}\n"))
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

/// Preserve the start time of each refusal while it still applies to the same reviewed head.
pub(super) fn refusal_times(
    dir: &Path,
    rows: &mut [Value],
    now: i64,
    unreadable: bool,
    act: bool,
) -> Vec<Value> {
    let last = act.then(|| live_observation(dir)).flatten();
    let previous = last
        .as_ref()
        .into_iter()
        .flat_map(|last| {
            ["pulls", "unobserved_refusals"]
                .into_iter()
                .flat_map(|field| last[field].as_array().into_iter().flatten())
        })
        .collect::<Vec<_>>();
    for row in rows.iter_mut() {
        let prior = previous.iter().find(|prior| {
            prior["pr"] == row["pr"] && prior["head"] == row["head"] && prior["act"] == row["act"]
        });
        let since = row["refusals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|reason| {
                (
                    reason.into(),
                    serde_json::json!(row["refusal_since"][reason]
                        .as_i64()
                        .or_else(|| prior.and_then(|prior| prior["refusal_since"][reason].as_i64()))
                        .unwrap_or(now)),
                )
            })
            .collect::<serde_json::Map<String, Value>>();
        row["refusal_since"] = Value::Object(since);
    }
    previous
        .into_iter()
        .filter(|prior| {
            unreadable
                && !rows
                    .iter()
                    .any(|row| row["pr"] == prior["pr"] && row["head"].is_string())
        })
        .filter_map(|prior| {
            let at = prior["refusal_since"]["queued-before"].as_i64()?;
            Some(
                serde_json::json!({"pr":prior["pr"], "head":prior["head"], "act":prior["act"],
                "refusal_since":{"queued-before": at}}),
            )
        })
        .collect()
}

/// Read the last live tick, ignoring a shadow observation left by an older version.
pub(crate) fn live_observation(dir: &Path) -> Option<Value> {
    fs::read(dir.join(LIVE_TICK))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|last| last["mode"] == "act")
}

pub(crate) const LIVE_TICK: &str = "last.json";
pub(crate) const SHADOW_TICKS: &str = "shadow.jsonl";

/// Read JSONL records independently, yielding no value for a torn or invalid line.
pub(super) fn json_lines(bytes: &[u8]) -> impl Iterator<Item = Option<Value>> + '_ {
    bytes.split_inclusive(|byte| *byte == b'\n').map(|line| {
        let complete = line.strip_suffix(b"\n")?;
        serde_json::from_slice(complete).ok()
    })
}

/// Read the latest shadow timer tick and count damaged lines independently of valid ticks.
pub(crate) fn shadow_observation(dir: &Path) -> (Option<Value>, usize) {
    let Ok(log) = fs::read(dir.join(SHADOW_TICKS)) else {
        return (None, 0);
    };
    let mut latest = None;
    let mut malformed = 0;
    for tick in json_lines(&log) {
        match tick {
            Some(tick) if tick["mode"] == "shadow" && tick["at"].is_i64() => latest = Some(tick),
            Some(tick) if tick["mode"] == "preview" => {}
            _ => malformed += 1,
        }
    }
    (latest, malformed)
}
