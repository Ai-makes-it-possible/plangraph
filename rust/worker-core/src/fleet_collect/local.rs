//! Measure the local host for the minute timer and read-only SSH observations.
use super::{Observation, Rss, Snapshot};
use crate::{
    admission::source::swap_in_rate,
    disk_runtime::{disk_space, DiskSpace},
    host_probe,
    hosts::{
        names::{registry_names, same_host},
        HostEntry, HostRegistry,
    },
    run::{
        record::{counts_against_writer_cap, valid_run_id},
        record_file::{read_json, ReadError},
        record_io::{atomic_write_private, ensure_private_dir},
    },
};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

/// Name the peer file separately from the replicated per-host histories.
pub(super) fn snapshot_path(host: &HostEntry) -> PathBuf {
    Path::new(&host.state_dir).join("fleet/local.json")
}

/// Measure the local host once and publish the reading without waiting for any peer.
pub fn collect_local(registry: &HostRegistry, state: &Path) -> io::Result<Snapshot> {
    collect_local_with(registry, state, disk_space)
}

/// Prefer a completed timer reading, or measure without taking its lock or writing state.
pub fn observe_local(registry: &HostRegistry, state: &Path) -> io::Result<Snapshot> {
    let path = snapshot_path(registry.self_host());
    let prior = match prior_snapshot(registry.self_host(), &path) {
        Some(row) if current_minute(&row) => return Ok(row),
        prior => prior,
    };
    let measured = measure(registry, state, &path, prior, disk_space);
    if let Some(completed) = prior_snapshot(registry.self_host(), &path).filter(current_minute) {
        return Ok(completed);
    }
    measured
}

/// Store the probe and both disk readings from a single measurement of the snapshot directory.
fn collect_local_with(
    registry: &HostRegistry,
    state: &Path,
    measure_disk: impl FnOnce(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Snapshot> {
    let host = registry.self_host();
    let path = snapshot_path(host);
    let dir = path.parent().expect("snapshot parent");
    ensure_private_dir(dir)?;
    let _guard = crate::lockfile::lock_for(&path.with_extension("lock"), Duration::from_secs(3))
        .map_err(io::Error::other)?;
    let prior = prior_snapshot(host, &path);
    let prior = match prior {
        Some(row) if current_minute(&row) => return Ok(row),
        prior => prior,
    };
    let row = measure(registry, state, &path, prior, measure_disk)?;
    atomic_write_private(&path, &serde_json::to_vec(&row)?)?;
    Ok(row)
}

/// Read a complete snapshot for this receiver's exact identity.
fn prior_snapshot(host: &HostEntry, path: &Path) -> Option<Snapshot> {
    read_json(path)
        .ok()
        .and_then(|v| serde_json::from_value::<Snapshot>(v).ok())
        .filter(|row| row.observation.probe.host_id == host.id)
}

/// Use a completed snapshot from the current minute without renewing its timestamp.
fn current_minute(row: &Snapshot) -> bool {
    let now = super::now();
    row.observation.probe.ts_ms / 1000 <= now && row.observation.probe.ts_ms / 60_000 == now / 60
}

/// Sample physical resources and occupancy without modifying the receiver's state.
fn measure(
    registry: &HostRegistry,
    state: &Path,
    path: &Path,
    prior: Option<Snapshot>,
    measure_disk: impl FnOnce(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Snapshot> {
    let proc = Path::new("/proc");
    let probe = host_probe::probe(&registry.self_host().id).map_err(io::Error::other)?;
    let swap_in_pages_per_s = prior
        .as_ref()
        .and_then(|prior| swap_in_rate(&prior.observation.probe, &probe));
    let counts = run_counts(state, registry)?;
    let disk = measure_disk(path.parent().expect("snapshot parent"))
        .and_then(DiskSpace::validate)
        .ok();
    let observation = Observation {
        probe,
        swap_in_pages_per_s,
        disk_pct: disk.map(|s| 100.0 * (s.total - s.free) as f64 / s.total as f64),
        runs: counts.runs,
        ready: counts.ready,
        sessions: counts.sessions,
        running_writers: counts.inventory_error.is_none().then_some(counts.writers),
        writer_inventory_error: counts.inventory_error,
        oom_kill: fs::read_to_string(proc.join("vmstat"))
            .ok()
            .and_then(|text| {
                text.lines()
                    .find_map(|line| line.strip_prefix("oom_kill ")?.trim().parse().ok())
            }),
        top_rss: top_rss(proc),
    };
    Ok(Snapshot {
        observation,
        state_disk_free_bytes: disk.map(|s| s.free),
    })
}

/// Read the configured filesystem once and retain its exact values in both fleet projections.
#[cfg(all(test, target_os = "linux"))]
#[test]
fn publishes_disk_measurement_from_snapshot_directory() {
    assert_disk_projection(
        Some(DiskSpace {
            free: 37,
            total: 80,
        }),
        None,
    );
}

/// A failed disk probe leaves physical readings and readiness semantics intact.
#[cfg(all(test, target_os = "linux"))]
#[test]
fn publishes_host_when_disk_probe_fails() {
    assert_disk_projection(None, None);
    assert_disk_projection(None, Some("fixture readiness failed"));
}

/// Check a controlled probe and readiness result through the local and round publishers.
#[cfg(all(test, target_os = "linux"))]
fn assert_disk_projection(disk: Option<DiskSpace>, refusal: Option<&str>) {
    use super::{publish, Readiness};
    use serde_json::json;
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let snapshot = scratch.path().join("snapshot");
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"fern","hosts":[{
            "id":"fern","aliases":[],"transport":"local","os":"linux","roles":["implement"],
            "state_dir":snapshot,"caps":{"max_runs":4,"max_writers":4,"max_seats":0,
            "max_sessions":1,"mem_floor_mb":1024},"warmup":{"warmup_s":1,"ramp_mb":{}},
            "session_mb":1,"repos":{}
        }]})
        .to_string(),
    )
    .unwrap();
    publish(
        &state,
        &registry,
        super::now,
        |_| {
            collect_local_with(&registry, &state, |dir| {
                assert_eq!(dir, snapshot.join("fleet"));
                disk.ok_or_else(|| io::Error::other("fixture disk unavailable"))
            })
        },
        |_| match refusal {
            Some(reason) => Err(reason.into()),
            None => Ok(Readiness {
                capabilities: serde_json::from_value(json!({"checked_at": super::now()})).unwrap(),
                work_free_bytes: Some(200),
                cargo_free_bytes: Some(190),
            }),
        },
    )
    .unwrap();
    let local = read_json(&snapshot.join("fleet/local.json")).unwrap();
    let request = read_json(&state.join("placement-shadow/implement.json")).unwrap();
    let host = &request["hosts"][0];
    let history = crate::fleet_series::read(&state.join("fleet/fern.ndjson")).unwrap();
    let bytes = disk.map(|_| json!(37));
    let pct = disk.map(|_| 53.75);
    assert_eq!(local.get("state_disk_free_bytes"), bytes.as_ref());
    assert_eq!(host.get("state_disk_free_bytes"), bytes.as_ref());
    assert_eq!(local["disk_pct"], json!(pct));
    assert_eq!(history[0].disk_pct, pct);
    assert!(host["load1"].is_number());
    assert!(host["mem_available_mb"].as_u64().is_some_and(|mb| mb > 0));
    assert_eq!(host["load1"], local["probe"]["load1"]);
    assert_eq!(host["mem_available_mb"], local["probe"]["mem_available_mb"]);
    assert!(host["observation_error"].is_null());
    assert_eq!(host["readiness_refusal"].as_str(), refusal);
    assert_eq!(
        host["work_free_bytes"].as_u64(),
        refusal.is_none().then_some(200)
    );
    assert_eq!(
        host["cargo_free_bytes"].as_u64(),
        refusal.is_none().then_some(190)
    );
}

#[derive(Default)]
struct RunCounts {
    runs: u64,
    ready: u64,
    writers: u64,
    sessions: BTreeSet<String>,
    inventory_error: Option<String>,
}

/// Count local records with the native writer-cap rule and retain the first invalid record.
fn run_counts(state: &Path, registry: &HostRegistry) -> io::Result<RunCounts> {
    let host = registry.self_host();
    let names = registry_names(registry);
    let mut counts = RunCounts::default();
    let entries = match fs::read_dir(state.join("runs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(counts),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let file = entry.file_name();
        let Some(id) = file.to_str().filter(|id| valid_run_id(id)) else {
            continue;
        };
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let row = match read_json(&entry.path().join("record.json")) {
            Ok(row) if row["run_id"] == id => row,
            Err(ReadError::Missing) => continue,
            _ => {
                counts
                    .inventory_error
                    .get_or_insert_with(|| format!("runs/{id}/record.json unreadable or invalid"));
                continue;
            }
        };
        let name = row["host"].as_str().unwrap_or_default();
        if !name.is_empty() && !same_host(&host.id, name, &names) {
            continue;
        }
        let status = row["status"].as_str().unwrap_or_default();
        if counts_against_writer_cap(&row) {
            counts.writers += 1;
        }
        match status {
            "queued" => counts.ready += 1,
            "running" => {
                counts.runs += 1;
                if let Some(session) = row["session_id"]
                    .as_str()
                    .or_else(|| row["session"].as_str())
                {
                    counts.sessions.insert(session.into());
                }
            }
            _ => {}
        }
    }
    Ok(counts)
}

/// Keep the five largest local resident sets for OOM investigations.
fn top_rss(proc: &Path) -> Vec<Rss> {
    let mut rows = Vec::new();
    for entry in fs::read_dir(proc).into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        let Ok(text) = fs::read_to_string(entry.path().join("status")) else {
            continue;
        };
        let Some(rss) = text.lines().find_map(|line| {
            line.strip_prefix("VmRSS:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        }) else {
            continue;
        };
        let name = text
            .lines()
            .find_map(|line| line.strip_prefix("Name:"))
            .unwrap_or("")
            .trim();
        rows.push(Rss {
            pid,
            name: name.into(),
            rss_mb: rss / 1024,
        });
    }
    rows.sort_by_key(|row| (std::cmp::Reverse(row.rss_mb), row.pid));
    rows.truncate(5);
    rows
}

/// Run counts distinguish occupation from running status and retain valid rows after corruption.
#[cfg(test)]
#[test]
fn run_counts_reads_record_files_and_matches_aliases() {
    use crate::hosts::names::FORMER_HOST_NAMES;
    use serde_json::json;
    let state = tempfile::tempdir().unwrap();
    let (former, current) = FORMER_HOST_NAMES[1];
    let registry = HostRegistry::from_json_str(&json!({"version":1,"self":"fern","hosts":[{
        "id":"fern","aliases":["fern-box",current],"os":"linux","transport":"local","roles":["implement"],
        "state_dir":state.path(),"warmup":{"warmup_s":1,"ramp_mb":{"implement":4096}},
        "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
        "session_mb":4096,"repos":{}
    }]}).to_string()).unwrap();
    let write = |id: &str, row: serde_json::Value| {
        let id = format!("run-{id}");
        let path = state.path().join("runs").join(id);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("record.json"), row.to_string()).unwrap();
    };
    write(
        "live",
        json!({"run_id":"run-live","host":"FERN-BOX","status":"running","role":"implement","session_id":"active"}),
    );
    write(
        "reviewer",
        json!({"run_id":"run-reviewer","host":"fern","status":"running","role":"review","session":"review-session"}),
    );
    write(
        "queued",
        json!({"run_id":"run-queued","host":"FERN","status":"queued","role":"implement"}),
    );
    write(
        "parked",
        json!({"run_id":"run-parked","host":"fern","status":"waiting","role":"implement","writer_place_released":true}),
    );
    write(
        "done",
        json!({"run_id":"run-done","status":"completed","role":"implement"}),
    );
    write(
        "hostless",
        json!({"run_id":"run-hostless","host":"","status":"waiting","role":"implement"}),
    );
    write(
        "fqdn",
        json!({"run_id":"run-fqdn","host":"fern-box.example.invalid.","status":"running","role":"implement"}),
    );
    write(
        "former",
        json!({"run_id":"run-former","host":former,"status":"waiting","role":"implement"}),
    );
    for (id, status, ended) in [
        ("stopped", "stopped", None),
        ("limited", "limited", Some(99)),
        ("orphaned", "orphaned", Some(99)),
        ("input", "needs_input", Some(99)),
        ("unknown", "unknown", None),
    ] {
        write(
            id,
            json!({"run_id":format!("run-{id}"),"host":"fern","role":"implement","status":status,"ended":ended}),
        );
    }
    for (id, flag) in [
        ("receipt", "origin_receipt"),
        ("overflow", "overflow_remote"),
    ] {
        let mut row = json!({"run_id":format!("run-{id}"),"host":"fern","status":"waiting","role":"implement"});
        row[flag] = json!(true);
        write(id, row);
    }
    write(
        "other",
        json!({"run_id":"run-other","host":"juniper","status":"running","role":"implement"}),
    );
    let verify = |inventory_error| {
        let counts = run_counts(state.path(), &registry).unwrap();
        assert_eq!((counts.runs, counts.ready, counts.writers), (3, 1, 4));
        assert_eq!(
            counts.sessions,
            ["active".into(), "review-session".into()].into()
        );
        assert_eq!(counts.inventory_error.as_deref(), inventory_error);
    };
    verify(None);
    write("corrupt", json!({"run_id":"different-id"}));
    verify(Some("runs/run-corrupt/record.json unreadable or invalid"));
}
