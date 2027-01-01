//! Compare the published and directly observed spawner inventories.

use super::{
    http::{age, timestamp},
    FLEET_AGE,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
    time::Duration,
};

struct Runs<'a> {
    at: i64,
    rows: BTreeMap<&'a str, &'a Value>,
}

/// Return the live running-row index of a host or a reason the reading is incomplete.
fn runs<'a>(view: &'a Value, host: &str, now: i64) -> Result<Runs<'a>, String> {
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
    let at = entry["collected_at"].as_str().and_then(timestamp);
    let elapsed = age(at, now, FLEET_AGE)?;
    let mut index = BTreeMap::new();
    for row in entry["agents"]
        .as_array()
        .ok_or("agents array unreadable")?
    {
        let state = row["state"].as_str().ok_or("run state missing")?;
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
    Ok(Runs {
        at: now - elapsed,
        rows: index,
    })
}

/// Only well-formed inventories can establish which hosts were expected on either side.
fn hosts(view: &Value) -> Result<BTreeSet<&str>, String> {
    view["hosts"]
        .as_array()
        .filter(|hosts| !hosts.is_empty())
        .ok_or("host list missing or empty")?
        .iter()
        .map(|host| {
            host["host"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or("host name missing".into())
        })
        .collect()
}

/// Name both sides of an asymmetric reading with age and item.
pub(super) fn compare(published: &Value, live: &Value, now: i64) -> Result<String, String> {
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
    let published_hosts = hosts(published).map_err(|reason| format!("publication: {reason}"))?;
    let live_hosts = hosts(live).map_err(|reason| format!("spawner: {reason}"))?;
    let mut faults = Vec::new();
    let mut count = 0;
    let mut unknown = 0;
    let mut newer = 0;
    let host_count = published_hosts.union(&live_hosts).count();
    for &host in published_hosts.union(&live_hosts) {
        let side = |view, label| {
            runs(view, host, now).map_err(|reason| format!("{host}: {label} {reason}"))
        };
        match (side(published, "publication"), side(live, "spawner")) {
            (Ok(a), Ok(b)) => {
                // The collector computes age_s against this host's collection clock.
                let lag = (b.at - a.at).max(0) as f64;
                let (a, b) = (a.rows, b.rows);
                for (rows, other, label) in [(&a, &b, "publication"), (&b, &a, "spawner")] {
                    for (id, row) in rows.iter().filter(|(id, _)| !other.contains_key(*id)) {
                        let item = row["item"].as_str().unwrap_or("unknown");
                        let age = row["age_s"].as_f64().filter(|seconds| *seconds >= 0.0);
                        if label == "spawner"
                            && row["state"] != "unknown"
                            && age.is_some_and(|age| age < lag)
                        {
                            newer += 1;
                            continue;
                        }
                        let age = age.map_or_else(|| "unknown".into(), |s| format!("{s:.0}s"));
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
                        match (row["state"] == "unknown", peer["state"] == "unknown") {
                            (true, true) => {
                                unknown += 1;
                                continue;
                            }
                            (true, false) | (false, true) => {
                                faults.push(format!(
                                    "{host} {id} has unknown liveness in only one inventory"
                                ));
                                continue;
                            }
                            (false, false) => count += 1,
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
            }
            (a, b) => faults.extend(a.err().into_iter().chain(b.err())),
        }
    }
    if faults.is_empty() {
        Ok(format!(
            "{count} matching runs across {host_count} hosts, {newer} started since publication, {unknown} paired rows with unknown liveness"
        ))
    } else {
        Err(faults.join(" | "))
    }
}

/// Collect once, through the spawner's bounded read-only inventory command.
pub(super) fn fleet(published: &Value) -> Result<String, String> {
    let home = std::env::var_os("HOME");
    collect(published, home.as_deref().map(Path::new), |command| {
        // Remote collection runs in parallel with a maximum 60-second host budget.
        pg_worker_core::host_command::capture_task(command, Duration::from_secs(75))
    })
}

/// Read the command's output using the same executable search as the publisher.
pub(super) fn collect(
    published: &Value,
    home: Option<&Path>,
    mut capture: impl FnMut(&mut Command) -> std::io::Result<std::process::Output>,
) -> Result<String, String> {
    let output = super::super::web::spawner_inventory(home, |program| {
        let mut command = Command::new(program);
        command
            .args(["agents-view", "--json"])
            .stdin(std::process::Stdio::null());
        capture(&mut command)
    })
    .map_err(|e| format!("spawner inventory unavailable: {}", e.kind()))?;
    if !output.status.success() {
        return Err(format!("spawner inventory failed: {}", output.status));
    }
    let live =
        serde_json::from_slice(&output.stdout).map_err(|_| "spawner inventory is unreadable")?;
    compare(published, &live, chrono::Utc::now().timestamp())
}
