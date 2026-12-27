//! Take the local minute reading once and publish it for bounded SSH reads from peers.
use super::{Observation, Rss};
use crate::{
    disk_runtime::disk_space,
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
};

/// Name the peer file separately from the replicated per-host histories.
pub(super) fn snapshot_path(host: &HostEntry) -> PathBuf {
    Path::new(&host.state_dir).join("fleet/local.json")
}

/// Measure the local host once and publish the reading without waiting for any peer.
pub fn collect_local(registry: &HostRegistry, state: &Path) -> io::Result<Observation> {
    collect_local_at(registry, state, super::now(), |id| {
        host_probe::probe(id).map_err(io::Error::other)
    })
}

/// Reuse this minute's reading or publish one new sample from the requested host.
fn collect_local_at(
    registry: &HostRegistry,
    state: &Path,
    now: u64,
    probe: impl FnOnce(&str) -> io::Result<host_probe::HostProbe>,
) -> io::Result<Observation> {
    let host = registry.self_host();
    let path = snapshot_path(host);
    ensure_private_dir(path.parent().expect("snapshot parent"))?;
    let _guard = crate::lockfile::try_lock(&path.with_extension("lock"))
        .map_err(io::Error::other)?
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "local observation already running",
            )
        })?;
    let proc = Path::new("/proc");
    let prior: Option<Observation> = read_json(&path)
        .ok()
        .and_then(|v| serde_json::from_value(v).ok());
    let prior = match prior.filter(|prior| prior.probe.host_id == host.id) {
        Some(row) if row.probe.ts_ms / 1000 <= now && row.probe.ts_ms / 60_000 == now / 60 => {
            return Ok(row);
        }
        prior => prior,
    };
    let mut probe = probe(&host.id)?;
    if probe.host_id != host.id
        || now.saturating_sub(probe.ts_ms / 1000) > crate::host_readiness::MAX_AGE_SECS
    {
        return Err(io::Error::other("missing fresh local host observation"));
    }
    probe.release = crate::admission::release::for_local_host(host);
    let swap_in_pages_per_s = prior
        .as_ref()
        .and_then(|prior| host_probe::swap_in_rate(&prior.probe, &probe));
    let counts = run_counts(state, registry)?;
    let row = Observation {
        probe,
        swap_in_pages_per_s,
        disk_pct: disk_space(path.parent().expect("snapshot parent"))
            .ok()
            .filter(|s| s.total > 0)
            .map(|s| 100.0 * s.total.saturating_sub(s.free) as f64 / s.total as f64),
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
    atomic_write_private(&path, &serde_json::to_vec(&row)?)?;
    Ok(row)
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The minute cache keeps its first sample and derives pressure only from fresh counters.
    #[test]
    fn cache_uses_two_readings_for_swap_rate_and_rejects_unknown() {
        let state = tempfile::tempdir().unwrap();
        let registry = HostRegistry::from_json_str(&json!({
            "version":1,"self":"fixture",
            "hosts":[{"id":"fixture","os":"linux","transport":"local","state_dir":state.path(),
                "aliases":[],"repos":{},"roles":["implement"],"session_mb":1024,
                "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
                "warmup":{"warmup_s":120,"ramp_mb":{"implement":1024}}}]
        }).to_string()).unwrap();
        let sample = |ts_ms, swap_in_pages| {
            Ok(serde_json::from_value(json!({
                "host_id":"fixture","os":"linux","mem_total_mb":8000,"mem_available_mb":6000,
                "swap_total_mb":4000,"swap_free_mb":0,"cpus":6,"load1":1.0,
                "ts_ms":ts_ms,"swap_in_pages":swap_in_pages
            }))
            .unwrap())
        };
        let first =
            collect_local_at(&registry, state.path(), 120, |_| sample(120_000, 100)).unwrap();
        assert_eq!(first.swap_in_pages_per_s, None);
        let hit = collect_local_at(&registry, state.path(), 149, |_| panic!("cache miss")).unwrap();
        assert_eq!(hit.probe.ts_ms, first.probe.ts_ms);
        let next =
            collect_local_at(&registry, state.path(), 180, |_| sample(180_000, 220)).unwrap();
        assert_eq!(next.swap_in_pages_per_s, Some(2.0));
        assert!(
            collect_local_at(&registry, state.path(), 240, |_| Err(io::Error::other(
                "unavailable"
            )))
            .is_err()
        );
        assert!(collect_local_at(
            &registry,
            state.path(),
            181 + crate::host_readiness::MAX_AGE_SECS,
            |_| sample(180_000, 220)
        )
        .is_err());
    }
}
