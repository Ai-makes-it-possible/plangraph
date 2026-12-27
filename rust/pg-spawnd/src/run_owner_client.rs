//! Refresh dispatcher mirrors from the admitting route's bounded lifecycle transport.
use pg_worker_core::run::{
    lifecycle::fleet_batch_keys,
    record::{is_terminal_status, valid_run_id},
    review_signal::is_origin_copy,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    time::Duration,
};

#[path = "run_owner_wait.rs"]
mod waiting;
pub(crate) use waiting::{read, wait, wait_spawn};
#[path = "run_owner_poll.rs"]
mod polling;
pub(crate) use polling::Poller;

pub(crate) const QUERY_BUDGET: Duration = Duration::from_secs(15);

/// Only the observed owner may supply these changing fields to an origin receipt.
const METADATA: &[&str] = &[
    "status",
    "started",
    "ended",
    "exit_code",
    "child_run_id",
    "final_head",
    "head_sha",
    "resume_number",
    "reason",
];

#[derive(Default, Deserialize, Serialize)]
struct Owner {
    cursor: u64,
    runs: BTreeMap<String, Value>,
    #[serde(default)]
    current_at: Option<i64>,
}

#[derive(Default, Deserialize, Serialize)]
struct Snapshot {
    hosts: BTreeMap<String, Owner>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    imports_tracked: bool,
}

#[derive(Default)]
pub(crate) struct View {
    snapshot: Snapshot,
    known: BTreeSet<String>,
    current: BTreeSet<String>,
}

impl Snapshot {
    /// Load the last atomically committed page set and its cursors.
    fn load(path: &Path) -> io::Result<Self> {
        match pg_spawnd::record_file::open_record(path) {
            Ok(file) => serde_json::from_reader(file).map_err(io::Error::from),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err(io::Error::other("owner projection unavailable")),
        }
    }
}

impl Owner {
    /// Verify that a page is contiguous before any file import or metadata update.
    fn checked_page<'a>(&self, page: &'a Value) -> Option<(&'a [Value], u64, bool)> {
        let rows = page["rows"].as_array()?;
        let more = page["more"].as_bool()?;
        let next = self.cursor.checked_add(rows.len() as u64)?;
        if page["next_cursor"].as_u64() != Some(next)
            || rows.len() > 100
            || more && rows.is_empty()
            || !rows
                .iter()
                .enumerate()
                .all(|(index, row)| row["seq"].as_u64() == Some(self.cursor + index as u64 + 1))
        {
            return None;
        }
        Some((rows, next, more))
    }

    /// Apply a contiguous page, skipping individual rows with unusable metadata.
    fn apply(&mut self, page: &Value, mut skipped: impl FnMut(u64)) -> Option<bool> {
        let (rows, next, more) = self.checked_page(page)?;
        for row in rows.iter().filter(|row| !is_origin_copy(row)) {
            let Some(id) = row["run_id"].as_str().filter(|id| valid_run_id(id)) else {
                skipped(row["seq"].as_u64().expect("validated sequence"));
                continue;
            };
            if row["status"].as_str().is_none_or(str::is_empty) {
                skipped(row["seq"].as_u64().expect("validated sequence"));
                continue;
            }
            if let Some(previous) = self.runs.get(id) {
                // Legacy native acknowledgements pin the owner's round start timestamp.
                // A delayed prior terminal is not evidence about that acknowledged round.
                if older(row, previous)
                    || row["generation"]
                        .as_u64()
                        .zip(previous["generation"].as_u64())
                        .is_some_and(|(row, previous)| row < previous)
                {
                    continue;
                }
            }
            let mut metadata = json!({
                "run_id": id, "role": row["role"], "run_kind": row["run_kind"],
                "item_key": row["item_key"], "generation": row["generation"],
            });
            for key in METADATA {
                metadata[*key] = row[*key].clone();
            }
            if let Some(keys) = fleet_batch_keys(row) {
                metadata["batch_admitted"] = json!(true);
                metadata["item_keys"] = json!(keys);
            }
            if let Some(error) = row["error"].as_str().filter(|error| error.len() <= 2048) {
                metadata["error"] = json!(error);
            }
            self.runs.insert(id.into(), metadata);
        }
        self.cursor = next;
        Some(more)
    }
}

/// A native round start comes from the owner and is copied verbatim into its acknowledgement.
fn older(candidate: &Value, prior: &Value) -> bool {
    (candidate["run_kind"] == "native-codex" || prior["run_kind"] == "native-codex")
        && candidate["started"]
            .as_f64()
            .zip(prior["started"].as_f64())
            .is_some_and(|(candidate, prior)| candidate < prior)
}

/// An explicit generation in a binding must match the incoming row.
fn same_generation(row: &Value, binding: &Value) -> bool {
    binding["generation"].is_null() || row["generation"] == binding["generation"]
}

/// Use the admitted host label, resolving configured registry aliases when needed.
fn owner_label<'a>(record: &'a Value, known: &'a BTreeSet<String>) -> Option<&'a str> {
    let host = record["host"].as_str()?;
    if let Some(name) = known.get(host) {
        return Some(name);
    }
    let registry = crate::worker_liveness::registry().ok()?;
    let owner = registry.resolve(host)?;
    known.iter().find_map(|name| {
        registry
            .resolve(name)
            .is_some_and(|entry| entry.id == owner.id)
            .then_some(name.as_str())
    })
}

impl View {
    /// Overlay only current observations from the run's bound owner.
    pub(crate) fn project(&self, record: Value) -> Value {
        let mut projected = Self::project_from(record, |record| {
            owner_label(record, &self.current)
                .and_then(|host| self.snapshot.hosts.get(host))
                .and_then(|owner| owner.runs.get(record["run_id"].as_str()?))
        });
        if projected["owner_freshness"] == "quarantined" {
            if let Some(error) = &self.snapshot.error {
                projected["remote_query_error"] = json!(error);
            }
        }
        projected
    }

    /// Read a captured owner's journal and project paired receipts without a live registry.
    pub(crate) fn replay_journal(state: &Path) -> io::Result<impl Fn(Value) -> Value> {
        let mut owner = Owner::default();
        loop {
            let page = pg_worker_core::run::lifecycle::page(state, owner.cursor)?;
            if !owner
                .apply(&page, |_| {})
                .ok_or_else(|| io::Error::other("invalid owner replay page"))?
            {
                break;
            }
        }
        Ok(move |record| {
            Self::project_from(record, |record| {
                // The bundle supplies one owner's records for the paired receipt IDs.
                record["host"]
                    .as_str()
                    .filter(|host| valid_label(host))
                    .and_then(|_| owner.runs.get(record["run_id"].as_str()?))
            })
        })
    }

    /// Check the observed row against the dispatcher receipt before overlaying live fields.
    fn project_from<'a>(
        mut record: Value,
        read_owner: impl FnOnce(&Value) -> Option<&'a Value>,
    ) -> Value {
        if !is_origin_copy(&record) {
            return record;
        }
        let row = read_owner(&record).filter(|row| {
            same_generation(row, &record)
                && (record["role"].is_null() || row["role"] == record["role"])
                && (row["run_kind"].is_null()
                    || record["run_kind"].is_null()
                    || row["run_kind"] == record["run_kind"])
        });
        // Legacy receipts can use a later start to prove a resumed round. A
        // dispatcher cancellation is durable even without an owner observation.
        let resumed = record["generation"].is_null()
            && row
                .and_then(|row| row["started"].as_f64())
                .zip(record["ended"].as_f64())
                .is_some_and(|(started, ended)| started > ended);
        if settled(&record)
            && !resumed
            && (record["status"] == "cancelled"
                || (row.is_none() && record["owner_freshness"] == "current")
                || row.is_some_and(|row| !settled(row)))
        {
            return record;
        }
        let Some(row) = row.filter(|row| !older(row, &record)) else {
            return quarantine(record);
        };
        let same_outcome = settled(&record)
            && ["status", "started", "ended", "exit_code"]
                .iter()
                .all(|key| row[*key] == record[*key]);
        let fields = record.as_object_mut().expect("origin receipt is an object");
        for key in METADATA {
            if row[*key].is_null() {
                fields.remove(*key);
            } else {
                fields.insert((*key).into(), row[*key].clone());
            }
        }
        if let Some(error) = row["error"].as_str().filter(|_| settled(row)) {
            fields.insert("error".into(), json!(error));
        } else if !same_outcome {
            fields.remove("error");
        }
        fields.remove("remote_query_error");
        fields.insert("owner_freshness".into(), json!("current"));
        record
    }

    /// Include live owner-only rows and retain their identity during an outage.
    pub(crate) fn fleet(&self) -> Vec<Value> {
        let diagnostic =
            |host: &str| json!({"host":host,"status":"unknown","reason":"host query failed"});
        let mut fleet: Vec<_> = self
            .snapshot
            .error
            .iter()
            .map(|reason| json!({"host":"remote-query","status":"unknown","reason":reason}))
            .collect();
        for host in &self.known {
            let fresh = self.current.contains(host);
            if !fresh {
                fleet.push(diagnostic(host));
            }
            if let Some(owner) = self.snapshot.hosts.get(host) {
                for row in owner.runs.values().filter(|row| !settled(row)) {
                    let mut row = row.clone();
                    row["host"] = json!(host);
                    fleet.push(if fresh { row } else { quarantine(row) });
                }
            }
        }
        fleet
    }
}

/// Preserve the run-owner binding while hiding any stale exit evidence.
fn quarantine(mut row: Value) -> Value {
    row["status"] = json!("unknown");
    row["reason"] = json!("owner state unavailable");
    row["ended"] = Value::Null;
    row["exit_code"] = Value::Null;
    row["owner_freshness"] = json!("quarantined");
    row
}

/// Configured host display labels are the only transport keys published in fleet replies.
fn valid_label(host: &str) -> bool {
    (1..=63).contains(&host.len())
        && host.as_bytes()[0].is_ascii_alphanumeric()
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

/// A recorded end makes a run terminal; a dry run has no process to wait for.
pub(crate) fn settled(row: &Value) -> bool {
    row["status"] == "dry_run"
        || row["ended"].is_number() && row["status"].as_str().is_some_and(is_terminal_status)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An owner-only run carries its whole admitted scope through the journal listing.
    #[test]
    fn owner_only_fleet_batch_lists_all_admitted_members() {
        use pg_worker_core::run::lifecycle;

        let state = tempfile::tempdir().unwrap();
        let keys = json!(["plangraph:ONE", "plangraph:TWO", "plangraph:THREE"]);
        let record = json!({"run_id":"run-batch", "status":"running", "role":"implement",
            "run_kind":"fleet-session", "admitted_base":"fixture-base",
            "item_key":keys[0], "item_keys":keys});
        let path = state.path().join("runs/run-batch/record.json");
        lifecycle::publish(state.path(), &path, &record).unwrap();
        let mut owner = Owner::default();
        let page = lifecycle::page(state.path(), 0).unwrap();
        assert_eq!(
            owner.apply(&page, |seq| panic!("bad row {seq}")),
            Some(false)
        );
        let host = "fixture-owner".to_owned();
        let view = View {
            snapshot: Snapshot {
                hosts: BTreeMap::from([(host.clone(), owner)]),
                ..Snapshot::default()
            },
            known: BTreeSet::from([host.clone()]),
            current: BTreeSet::from([host]),
        };
        let rows = view.fleet();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["item_keys"], keys);
        assert_eq!(rows[0]["batch_admitted"], true);
    }

    #[test]
    /// A bad row cannot prevent later rows or the page cursor from advancing.
    fn bad_owner_row_does_not_block_the_host() {
        let mut owner = Owner::default();
        assert_eq!(
            owner.apply(
                &json!({"next_cursor": 3, "more": false, "rows": [
                    {"seq": 1, "run_id": "run-first", "status": "running"},
                    {"seq": 2, "run_id": "run-bad", "status": null},
                    {"seq": 3, "run_id": "run-next", "status": "failed", "ended": 4}
                ]}),
                |seq| assert_eq!(seq, 2)
            ),
            Some(false)
        );
        assert_eq!(owner.cursor, 3);
        assert!(!owner.runs.contains_key("run-bad"));
        assert!(settled(&owner.runs["run-next"]));
    }
}
