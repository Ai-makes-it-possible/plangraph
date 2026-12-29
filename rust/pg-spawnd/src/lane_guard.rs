//! Admission guard: one plan-item key has one live writer lane on a host.
//!
//! A key is held on one host iff a run record of role implement that has not released its
//! ownership names it in `item_key`, `item_keys` or (for a record without admitted keys) its
//! brief. A record whose liveness cannot be decided holds every requested key and refuses
//! the launch as `lane_unreadable`. A writer launch is also held by unmerged remote branches
//! (`lane_branches`). The check does not reserve: starts are serialized by the Keeper claim
//! (`lane_claim`), which needs a configured Keeper.

use crate::record_file::{read_json, ReadError};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// The most keys one launch holds: the run record keeps a batch of at most this many.
pub const MAX_KEYS: usize = pg_worker_core::run::record::MAX_ITEM_KEYS;

/// A lane that holds item keys: a live spawner run, or state that cannot be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lane {
    pub name: String,
    pub keys: Vec<String>,
    pub source: &'static str,
}

/// Where the lanes of a set of keys come from.
pub trait LaneSource {
    fn lanes(&self, keys: &[String]) -> Vec<Lane>;
}

/// The run records of one spawner state directory.
pub struct Observed {
    pub state: PathBuf,
}

impl LaneSource for Observed {
    fn lanes(&self, keys: &[String]) -> Vec<Lane> {
        let runs = scan_runs(&self.state);
        let mut lanes = run_lanes(&runs.records);
        // A run record that cannot be judged may hold any key: dispatch refuses until it can.
        lanes.extend(runs.unreadable.iter().map(|name| Lane {
            name: format!("unreadable run record {name}"),
            keys: keys.to_vec(),
            source: "unreadable",
        }));
        lanes
    }
}

/// Why an admission refused. `code` is the stable reason of the MCP error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

impl Refusal {
    fn new(code: &'static str, message: String) -> Self {
        Self { code, message }
    }
}

/// The item-key grammar of run records and cards; worker-core holds the one definition.
pub use pg_worker_core::run::record::valid_item_key as valid_key;

/// The key a record or card holds: validated by the key grammar alone, as the spawner stores it.
fn record_key(value: &str) -> Option<String> {
    valid_key(value).then(|| normalize(value))
}

/// The keys one launch asks for. A versioned batch input assigns exactly its typed
/// `items[].key`; any other brief assigns the keys of its statement lines. The normalized keys
/// of the launch card come after them.
pub fn launch_keys(prompt: &str, extra: &[String]) -> Result<Vec<String>, String> {
    let keys = match crate::batch_writer_brief::typed_keys(prompt) {
        Some(typed) => typed?,
        None => item_keys(prompt),
    };
    Ok(canonical_keys(keys.iter().chain(extra)))
}

/// Normalize and deduplicate validated brief and card keys without changing their order.
pub(crate) fn canonical_keys<'a>(keys: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    keys.into_iter()
        .map(|key| normalize(key))
        .filter(|key| seen.insert(key.clone()))
        .collect()
}

/// Read the item keys from the fixed statement forms of a plain writer brief.
pub use pg_worker_core::test_postgres::brief_keys as item_keys;

/// A key as run records keep it: a repeated project prefix of the id part is dropped, so
/// `demo:demo:ITEM` and `demo:ITEM` are one key. The id part keeps every later colon.
pub use pg_worker_core::run::record::normalize_item_key as normalize;

/// The run records of a state directory that hold their keys (by directory name), and the names of
/// those whose liveness cannot be decided: they hold every key. A record that vanished
/// meanwhile is neither.
pub struct RunScan {
    pub records: Vec<(String, Value)>,
    pub unreadable: Vec<String>,
}

/// Roles a run record may carry that only read an item, never own it.
const READING_ROLES: [&str; 5] = ["review", "orchestrate", "research", "fix", "judge"];

/// What a record's status and role say about its keys.
#[derive(Debug, PartialEq, Eq)]
enum Liveness {
    /// Not a lane of this host, or ended and released: it holds nothing.
    Free,
    Holds,
    /// The record cannot be judged.
    Unreadable,
}

/// The explicit receipt marker the spawner writes: only `true` marks another host's run.
fn receipt(value: &Value) -> bool {
    *value == Value::Bool(true)
}

/// A record is judged in this order: a receipt of another host's run first, then its status by
/// the shared ownership rule (`run_finished`: ended and no surviving process), then, for a
/// record that still owns its keys, its role. A native writer that was stopped keeps its keys.
fn liveness(record: &Value) -> Liveness {
    if !record.is_object() {
        return Liveness::Unreadable;
    }
    if receipt(&record["overflow_remote"]) || receipt(&record["origin_receipt"]) {
        return Liveness::Free;
    }
    let owns = if record["status"] == "stopped" {
        true
    } else {
        match pg_worker_core::run_finished(record) {
            Ok(finished) => !finished,
            Err(_) => return Liveness::Unreadable,
        }
    };
    if !owns {
        return Liveness::Free;
    }
    match record["role"].as_str() {
        Some("implement") => Liveness::Holds,
        Some(role) if READING_ROLES.contains(&role) => Liveness::Free,
        _ => Liveness::Unreadable,
    }
}

pub fn scan_runs(state: &Path) -> RunScan {
    let mut scan = RunScan {
        records: Vec::new(),
        unreadable: Vec::new(),
    };
    let entries = match fs::read_dir(state.join("runs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return scan,
        Err(_) => {
            scan.unreadable.push("runs directory".into());
            return scan;
        }
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) if entry.file_name().to_string_lossy().starts_with("run-") => {
                paths.push(entry.path().join("record.json"));
            }
            Ok(_) => {}
            Err(_) => scan.unreadable.push("runs directory entry".into()),
        }
    }
    paths.sort();
    for path in paths {
        match read_json(&path) {
            Ok(record)
                if record["run_kind"] == "native-codex"
                    && record["status"] == "running"
                    && record["registration_starter_pid"].is_u64()
                    && crate::lane_launch::start_failure(&path)
                        .is_ok_and(|fence| fence.is_some()) => {}
            Ok(record) => match liveness(&record) {
                Liveness::Holds => scan.records.push((run_name(&path), record)),
                Liveness::Free => {}
                Liveness::Unreadable => scan.unreadable.push(run_name(&path)),
            },
            Err(ReadError::Missing) => {}
            Err(ReadError::Invalid) => scan.unreadable.push(run_name(&path)),
        }
    }
    scan
}

fn run_name(record: &Path) -> String {
    record
        .parent()
        .and_then(Path::file_name)
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// The keys one holding run record names. Its admitted `item_keys` are the whole membership when
/// the record says they were admitted; any other record also holds the keys of its saved brief.
pub fn record_keys(record: &Value) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    // Record keys are read by the key grammar itself, never through the heading parser.
    keys.extend(record["item_key"].as_str().and_then(record_key));
    for key in record["item_keys"].as_array().into_iter().flatten() {
        keys.extend(key.as_str().and_then(record_key));
    }
    if record["lane_admitted"] != true {
        if let Some(brief) = record["manifest"]["brief"].as_str() {
            keys.extend(item_keys(brief));
        }
    }
    keys
}

/// The supervisor publishes that the `item_keys` of its run were admitted by `lane-admit`, as the
/// private launch request says. Only `overflow.native_spawn` writes that request, and only after
/// `lane-admit` set the mark: a mark on a public card never reaches it.
pub fn publish_marker(request: &Value, record: &mut Value) {
    if request["card"]["lane_admitted"] == true {
        record["lane_admitted"] = Value::Bool(true);
        if let Some(reason) = request["card"]["lane_override"].as_str() {
            record["lane_override"] = Value::String(reason.to_owned());
        }
    }
}

/// A live writer run holds its `item_key`, its `item_keys` and the keys of its brief, as
/// `record_keys` says. It is named by its fleet session, else its run id, else its directory.
/// Review and orchestration runs only read an item.
pub fn run_lanes(runs: &[(String, Value)]) -> Vec<Lane> {
    runs.iter()
        .filter(|(_, record)| record["role"] == "implement")
        .filter_map(|(directory, record)| {
            let name = [&record["fleet_session_name"], &record["run_id"]]
                .into_iter()
                .find_map(Value::as_str)
                .unwrap_or(directory);
            let keys = record_keys(record);
            (!keys.is_empty()).then(|| Lane {
                name: name.to_owned(),
                keys: keys.into_iter().collect(),
                source: "run",
            })
        })
        .collect()
}

/// Refuse every key of `keys` another live lane holds, naming the lane. State the guard cannot
/// judge is a refusal of its own and comes first.
pub fn refuse_held(keys: &[String], lanes: &[Lane]) -> Result<(), Refusal> {
    let unreadable: Vec<&str> = lanes
        .iter()
        .filter(|lane| {
            lane.source == "unreadable" && keys.iter().any(|key| lane.keys.contains(key))
        })
        .map(|lane| lane.name.as_str())
        .collect();
    if !unreadable.is_empty() {
        return Err(Refusal::new(
            "lane_unreadable",
            format!(
                "lane_unreadable: {}; the keys cannot be admitted until that state can be read",
                unreadable.join("; ")
            ),
        ));
    }
    let held: Vec<String> = keys
        .iter()
        .filter_map(|key| {
            lanes
                .iter()
                .find(|lane| lane.keys.contains(key))
                .map(|lane| {
                    let way_out = if lane.source == "branch" {
                        ", merge or delete that branch to free the key"
                    } else {
                        ""
                    };
                    format!(
                        "{key} is held by live lane {} ({}){way_out}",
                        lane.name, lane.source
                    )
                })
        })
        .collect();
    if held.is_empty() {
        return Ok(());
    }
    Err(Refusal::new(
        "lane_collision",
        format!("lane_collision: {}", held.join("; ")),
    ))
}

/// The admission check of a launch: its keys, and `extra` keys the launch card names, against
/// the observed lanes. Returns the keys admitted. A lane the guard cannot judge refuses first;
/// more keys than a run record keeps are refused after the lanes.
pub fn admit(
    prompt: &str,
    extra: &[String],
    source: &dyn LaneSource,
) -> Result<Vec<String>, Refusal> {
    let keys =
        launch_keys(prompt, extra).map_err(|message| Refusal::new("batch_input", message))?;
    check_keys(&keys, source)?;
    Ok(keys)
}

/// Check an already parsed set of launch keys against the local roster.
pub(crate) fn check_keys(keys: &[String], source: &dyn LaneSource) -> Result<(), Refusal> {
    let lanes = if keys.is_empty() {
        Vec::new()
    } else {
        source.lanes(keys)
    };
    refuse_held(keys, &lanes)?;
    if keys.len() > MAX_KEYS {
        return Err(Refusal::new(
            "lane_too_many_keys",
            format!("lane_too_many_keys: a launch holds at most {MAX_KEYS} item keys"),
        ));
    }
    Ok(())
}

pub use crate::lane_launch::{admit_launch, LaunchRequest};

#[cfg(test)]
#[path = "lane_guard_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "lane_guard_branch_tests.rs"]
mod branch_tests;
