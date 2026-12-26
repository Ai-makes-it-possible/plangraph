//! Compare the published and directly observed spawner inventories.

use super::{
    http::{age, timestamp},
    FLEET_AGE, HOSTS,
};
use serde_json::Value;
use std::{collections::BTreeMap, process::Command, time::Duration};

/// Return the live running-row index of a host or a reason the reading is incomplete.
fn runs<'a>(view: &'a Value, host: &str, now: i64) -> Result<BTreeMap<&'a str, &'a Value>, String> {
    let mut matches = view["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["host"] == host);
    let entry = matches.next().ok_or("host absent")?;
    if matches.next().is_some() {
        return Err("duplicate host".into());
    }
    if entry["readable"] != true {
        return Err("list unreadable".into());
    }
    if entry["stale"] != false
        || entry["failed_sources"]
            .as_array()
            .is_none_or(|failures| !failures.is_empty())
    {
        return Err("host stale or a run source unreadable".into());
    }
    age(
        entry["collected_at"].as_str().and_then(timestamp),
        now,
        FLEET_AGE,
    )?;
    let mut index = BTreeMap::new();
    for row in entry["agents"]
        .as_array()
        .ok_or("agents array unreadable")?
    {
        let state = row["state"]
            .as_str()
            .filter(|state| *state != "unknown")
            .ok_or("run state unknown")?;
        if matches!(
            state,
            "queued" | "done" | "stopped" | "failed" | "cancelled"
        ) {
            continue;
        }
        let id = row["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("run id unknown")?;
        if index.insert(id, row).is_some() {
            return Err(format!("duplicate run {id}"));
        }
    }
    Ok(index)
}

/// Name both sides of an asymmetric reading with age and item.
pub(super) fn compare(
    published: &Value,
    live: &Value,
    hosts: &[&str],
    now: i64,
) -> Result<String, String> {
    age(
        published["generated_at"].as_str().and_then(timestamp),
        now,
        FLEET_AGE,
    )?;
    age(
        live["generated_at"].as_str().and_then(timestamp),
        now,
        FLEET_AGE,
    )?;
    let mut faults = Vec::new();
    let mut count = 0;
    for host in hosts {
        let side = |view, label| {
            runs(view, host, now).map_err(|reason| format!("{host}: {label} {reason}"))
        };
        match (side(published, "publication"), side(live, "spawner")) {
            (Ok(a), Ok(b)) => {
                for (rows, other, label) in [(&a, &b, "publication"), (&b, &a, "spawner")] {
                    for (id, row) in rows.iter().filter(|(id, _)| !other.contains_key(*id)) {
                        let item = row["item"].as_str().unwrap_or("unknown");
                        let age = row["age_s"]
                            .as_f64()
                            .map_or_else(|| "unknown".into(), |s| format!("{s:.0}s"));
                        faults.push(format!("{host} {item} age={age} {id} only in {label}"));
                    }
                }
                for (id, row) in &a {
                    if let Some(peer) = b.get(id) {
                        let (item, expected) = (row["item"].as_str(), peer["item"].as_str());
                        if item != expected {
                            faults.push(format!(
                                "{host} {id} has publication item {} and spawner item {}",
                                item.unwrap_or("unknown"),
                                expected.unwrap_or("unknown")
                            ));
                        }
                        if [*row, *peer].iter().any(|entry| {
                            entry["age_s"].as_f64().is_none_or(|seconds| seconds < 0.0)
                        }) {
                            faults.push(format!(
                                "{host} {} age=unknown {id}",
                                item.unwrap_or("unknown")
                            ));
                        }
                    }
                }
                count += a.len();
            }
            (a, b) => faults.extend(a.err().into_iter().chain(b.err())),
        }
    }
    if faults.is_empty() {
        Ok(format!(
            "{count} matching runs across {} hosts",
            hosts.len()
        ))
    } else {
        Err(faults.join(" | "))
    }
}

/// Collect once, through the spawner's bounded read-only inventory command.
pub(super) fn fleet(published: &Value) -> Result<String, String> {
    let mut command = Command::new("pg-spawnd");
    command
        .args(["agents-view", "--json"])
        .stdin(std::process::Stdio::null());
    let output = pg_worker_core::host_command::capture_task(&mut command, Duration::from_secs(45))
        .map_err(|e| format!("spawner inventory unavailable: {}", e.kind()))?;
    if !output.status.success() {
        return Err(format!("spawner inventory failed: {}", output.status));
    }
    let live =
        serde_json::from_slice(&output.stdout).map_err(|_| "spawner inventory is unreadable")?;
    compare(published, &live, &HOSTS, chrono::Utc::now().timestamp())
}
