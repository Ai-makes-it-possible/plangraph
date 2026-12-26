//! Refresh dispatcher mirrors from the admitting route's bounded lifecycle transport.
use crate::adapter::Adapter;
use pg_worker_core::run::{
    record::{is_terminal_status, valid_run_id},
    record_io::{atomic_write_private, ensure_private_dir},
    review_signal::is_origin_copy,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    time::{Duration, Instant},
};

#[path = "run_owner_wait.rs"]
mod waiting;
pub(crate) use waiting::{read, wait, wait_spawn};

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
}

#[derive(Default, Deserialize, Serialize)]
struct Snapshot {
    hosts: BTreeMap<String, Owner>,
}

#[derive(Default)]
pub(crate) struct View {
    snapshot: Snapshot,
    known: BTreeSet<String>,
    current: BTreeSet<String>,
    unavailable: bool,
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
    /// Validate a whole page before changing either the rows or the cursor.
    fn apply(&mut self, page: &Value) -> Option<bool> {
        let rows = page["rows"].as_array()?;
        let more = page["more"].as_bool()?;
        let next = self.cursor.checked_add(rows.len() as u64)?;
        if page["next_cursor"].as_u64() != Some(next)
            || rows.len() > 100
            || more && rows.is_empty()
            || !rows.iter().enumerate().all(|(index, row)| {
                row["seq"].as_u64() == Some(self.cursor + index as u64 + 1)
                    && row["run_id"].as_str().is_some_and(valid_run_id)
                    && row["status"].is_string()
            })
        {
            return None;
        }
        for row in rows.iter().filter(|row| !is_origin_copy(row)) {
            let id = row["run_id"].as_str().expect("validated run ID");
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
    /// Pull validated owner pages, writing each complete page with its cursor.
    pub(crate) fn refresh(state: &Path, budget: Duration) -> Self {
        if !state.is_dir()
            || crate::doctor_sources::inventory_path()
                .try_exists()
                .is_ok_and(|exists| !exists)
        {
            return Self::default();
        }
        Self::collect(state, budget).unwrap_or_else(|_| {
            let snapshot = Snapshot::load(&state.join("run-lifecycle/owner-projection.json"))
                .unwrap_or_default();
            let known = snapshot
                .hosts
                .keys()
                .filter(|host| valid_label(host))
                .cloned()
                .collect();
            Self {
                snapshot,
                known,
                unavailable: true,
                ..Self::default()
            }
        })
    }

    /// Collect incrementally and publish with a short lock after transport returns.
    fn collect(state: &Path, budget: Duration) -> io::Result<Self> {
        let directory = state.join("run-lifecycle");
        ensure_private_dir(&directory)?;
        let path = directory.join("owner-projection.json");
        let mut view = Self {
            snapshot: Snapshot::load(&path)?,
            ..Self::default()
        };
        let began = Instant::now();
        let mut invalid = BTreeSet::new();
        loop {
            let remaining = budget.saturating_sub(began.elapsed());
            if remaining.is_zero() {
                view.unavailable = view.known.is_empty();
                return Ok(view);
            }
            let cursors: BTreeMap<_, _> = view
                .snapshot
                .hosts
                .iter()
                .map(|(host, owner)| (host.clone(), owner.cursor))
                .collect();
            let request = json!({"hosts": cursors}).to_string();
            let (code, bytes, _) = Adapter(state)
                .run(
                    &["runs".into(), "--changed-since".into(), request],
                    remaining,
                )
                .map_err(|_| io::Error::other("owner query failed"))?;
            if code != 0 {
                return Err(io::Error::other("owner query failed"));
            }
            let output: Value = serde_json::from_slice(&bytes)?;
            let hosts = output["hosts"]
                .as_object()
                .ok_or_else(|| io::Error::other("missing owner pages"))?;
            view.known = hosts
                .keys()
                .filter(|host| valid_label(host))
                .cloned()
                .collect();
            let lock_budget = budget
                .saturating_sub(began.elapsed())
                .min(Duration::from_millis(250));
            let _lock = pg_worker_core::lockfile::lock_for(
                &directory.join("owner-projection.lock"),
                lock_budget,
            )
            .map_err(io::Error::other)?;
            let mut committed = Snapshot::load(&path)?;
            let mut changed = false;
            let mut more = false;
            view.current.clear();
            for host in &view.known {
                if invalid.contains(host) {
                    continue;
                }
                let owner = committed.hosts.entry(host.clone()).or_default();
                if owner.cursor != cursors.get(host).copied().unwrap_or_default() {
                    more = true;
                    continue;
                }
                let from = owner.cursor;
                match owner.apply(&hosts[host]) {
                    Some(pending) => {
                        import_chain(state, host, &view.known, &hosts[host])?;
                        more |= pending;
                        changed |= from != owner.cursor;
                        if !pending {
                            view.current.insert(host.clone());
                        }
                    }
                    None => {
                        invalid.insert(host.clone());
                    }
                }
            }
            if changed {
                atomic_write_private(&path, &serde_json::to_vec(&committed)?)?;
            }
            view.snapshot = committed;
            if !more {
                return Ok(view);
            }
        }
    }

    /// Overlay only current observations from the run's bound owner.
    pub(crate) fn project(&self, record: Value) -> Value {
        Self::project_from(record, |record| {
            owner_label(record, &self.current)
                .and_then(|host| self.snapshot.hosts.get(host))
                .and_then(|owner| owner.runs.get(record["run_id"].as_str()?))
        })
    }

    /// Read a captured owner's journal and project paired receipts without a live registry.
    pub(crate) fn replay_journal(state: &Path) -> io::Result<impl Fn(Value) -> Value> {
        let mut owner = Owner::default();
        loop {
            let page = pg_worker_core::run::lifecycle::page(state, owner.cursor)?;
            if !owner
                .apply(&page)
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
            && (record["status"] == "cancelled" || row.is_some_and(|row| !settled(row)))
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
            .unavailable
            .then(|| diagnostic("remote-query"))
            .into_iter()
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

/// Import owner evidence only for a dispatcher receipt bound to the serving computer.
fn import_chain(
    state: &Path,
    host: &str,
    known: &BTreeSet<String>,
    page: &Value,
) -> io::Result<()> {
    for row in page["rows"].as_array().into_iter().flatten() {
        let (Some(run), Some(chain)) = (row["run_id"].as_str(), row["chain"].as_object()) else {
            continue;
        };
        let Ok(local) = crate::records::read_local_record(state, run) else {
            continue;
        };
        if !is_origin_copy(&local)
            || owner_label(&local, known) != Some(host)
            || !same_generation(row, &local)
            || is_origin_copy(row)
        {
            continue;
        }
        for (file, receipt) in chain {
            let owner = local["host"].as_str().expect("verified owner label");
            pg_worker_core::run::chain_record::import(state, run, owner, file, receipt, false)?;
        }
    }
    Ok(())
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
