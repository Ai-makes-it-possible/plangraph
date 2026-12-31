//! Session registrations attest fleet roles independently of their host process's other work.
use super::matches::tag;
use crate::agent_view_liveness::{ended, Found, Source};
use crate::agent_view_processes::Running;
use crate::agent_view_projection::project;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
};

const FIELD: &str = "fleet_role";

/// A row from ordinary matching or from a verified role registration.
pub(super) enum RowRecord<'a> {
    Ordinary(&'a Found, bool),
    Registered(RegisteredRole<'a>),
}

/// A present marker opts even an invalid registration out of legacy session matching.
pub(super) fn marked(kind: Source, record: &Value) -> bool {
    kind == Source::Session && record.get(FIELD).is_some()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Holder<'a> {
    pid: u32,
    start_time: u64,
    boot_id: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Activity {
    Turn,
    EventWait,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct RegisteredRole<'a> {
    key: &'a str,
    generation: u64,
    started: u64,
    expires: u64,
    provider: &'a str,
    label: &'a str,
    activity: Activity,
    holder: Holder<'a>,
}

impl<'a> RegisteredRole<'a> {
    /// Read only the registration contract and the session's authoritative launch fields.
    fn read(record: &'a Value, key: &'a str, generation: u64) -> Option<Self> {
        let role = &record[FIELD];
        if role["version"].as_u64() != Some(1) || ended(record) {
            return None;
        }
        let provider = role["provider"]
            .as_str()
            .filter(|provider| matches!(*provider, "codex" | "claude"))?;
        let label = role["public_label"].as_str().filter(|label| {
            label.len() <= 48
                && label.bytes().any(|byte| byte.is_ascii_alphanumeric())
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'-'))
        })?;
        let holder = &role["holder"];
        let pid = u32::try_from(holder["pid"].as_u64()?)
            .ok()
            .filter(|pid| *pid > 0)?;
        Some(Self {
            key,
            generation,
            started: record["ts"].as_u64().filter(|started| *started > 0)?,
            expires: role["lease_expires_ts"].as_u64()?,
            provider,
            label,
            activity: match role["activity"].as_str() {
                Some("turn") => Activity::Turn,
                Some("event_wait") => Activity::EventWait,
                _ => Activity::Unknown,
            },
            holder: Holder {
                pid,
                start_time: holder["start_time"].as_u64()?,
                boot_id: holder["boot_id"].as_str()?,
            },
        })
    }

    /// Match the agent itself or its wrapper, excluding unrelated ancestor processes.
    pub(super) fn holds(&self, process: &Running) -> bool {
        process.program == self.provider
            && process
                .worker_identities()
                .contains(&(self.holder.pid, self.holder.start_time))
    }

    /// Send only the public role fields through the normal inventory projection.
    pub(super) fn row(&self, host: &str, now: f64) -> Value {
        let (state, wait) = match self.activity {
            Activity::Turn => ("running", None),
            Activity::EventWait => ("waiting", Some("next_event")),
            Activity::Unknown => ("unknown", None),
        };
        let id = tag(&format!(
            "fleet-role:{}:{host}:{}:{}",
            host.len(),
            self.generation,
            self.key
        ));
        project(
            &json!({"id": id, "name": self.label, "role": "coordinator", "started": self.started,
                "state": state, "wait": wait, "started_by": "spawner"}),
            host,
            Some(self.provider),
            Some(now),
        )
    }
}

/// Select the current generation before probing its exact holder and lease.
pub(super) fn current<'a>(
    records: &'a [Found],
    proc_root: &Path,
    now: f64,
) -> Vec<RegisteredRole<'a>> {
    if records.is_empty() || !cfg!(target_os = "linux") {
        return vec![];
    }
    let Ok(boot_id) = fs::read_to_string(proc_root.join("sys/kernel/random/boot_id")) else {
        return vec![];
    };
    let boot_id = boot_id.trim();
    if boot_id.is_empty() {
        return vec![];
    }
    let mut newest = BTreeMap::new();
    let mut unranked = HashSet::new();
    for found in records {
        let record = &found.record;
        let Some(key) = record["name"].as_str().filter(|key| !key.trim().is_empty()) else {
            continue;
        };
        let Some(generation) = record["seq"].as_u64().filter(|seq| *seq > 0) else {
            unranked.insert(key);
            continue;
        };
        let role = RegisteredRole::read(record, key, generation);
        let latest = newest.entry(key).or_insert((generation, role));
        if generation > latest.0 {
            *latest = (generation, role);
        } else if generation == latest.0 && latest.1 != role {
            latest.1 = None;
        }
    }

    let mut observed = HashMap::new();
    newest
        .into_values()
        .filter_map(|(_, role)| role)
        .filter(|role| {
            !unranked.contains(role.key)
                && (role.started as f64..role.expires as f64).contains(&now)
                && role.holder.boot_id == boot_id
                && *observed
                    .entry(role.holder)
                    .or_insert_with(|| process_alive(proc_root, role.holder))
        })
        .collect()
}

/// An exact Linux start tick in a live process state proves the holder is present.
#[cfg(target_os = "linux")]
fn process_alive(proc_root: &Path, holder: Holder<'_>) -> bool {
    fs::read_to_string(proc_root.join(holder.pid.to_string()).join("stat"))
        .ok()
        .and_then(|stat| pg_worker_core::run::group_unix::parse_stat(&stat))
        .is_some_and(|(state, _, start)| {
            start == holder.start_time
                && matches!(state, 'R' | 'S' | 'D' | 'T' | 't' | 'I' | 'K' | 'W' | 'P')
        })
}

/// This platform has no Linux process identity evidence.
#[cfg(not(target_os = "linux"))]
fn process_alive(_: &Path, _: Holder<'_>) -> bool {
    false
}
