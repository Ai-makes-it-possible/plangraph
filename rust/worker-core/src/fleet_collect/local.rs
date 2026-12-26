//! Take the local minute reading once and publish it for bounded SSH reads from peers.
use super::{Observation, Rss};
use crate::{
    admission::source::swap_in_rate,
    disk_runtime::disk_space,
    host_probe,
    hosts::HostEntry,
    run::{
        record::valid_run_id,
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
pub fn collect_local(host: &HostEntry, state: &Path) -> io::Result<Observation> {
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
    let now = super::now();
    let prior = match prior.filter(|prior| prior.probe.host_id == host.id) {
        Some(row) if row.probe.ts_ms / 1000 <= now && row.probe.ts_ms / 60_000 == now / 60 => {
            return Ok(row);
        }
        prior => prior,
    };
    let probe = host_probe::probe(&host.id).map_err(io::Error::other)?;
    let swap_in_pages_per_s = prior
        .as_ref()
        .and_then(|prior| swap_in_rate(&prior.probe, &probe));
    let (runs, ready, sessions) = run_counts(state, &host.id)?;
    let row = Observation {
        probe,
        swap_in_pages_per_s,
        disk_pct: disk_space(path.parent().expect("snapshot parent"))
            .ok()
            .filter(|s| s.total > 0)
            .map(|s| 100.0 * s.total.saturating_sub(s.free) as f64 / s.total as f64),
        runs,
        ready,
        sessions,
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

/// Count native queued and running records, collecting unique active session identifiers.
fn run_counts(state: &Path, host: &str) -> io::Result<(u64, u64, BTreeSet<String>)> {
    let entries = match fs::read_dir(state.join("runs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((0, 0, BTreeSet::new()))
        }
        Err(error) => return Err(error),
    };
    let (mut runs, mut ready, mut sessions) = (0, 0, BTreeSet::new());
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
            _ => return Err(io::Error::other("unreadable fleet run record")),
        };
        if row["host"] != host {
            continue;
        }
        match row["status"].as_str() {
            Some("queued") => ready += 1,
            Some("running") => {
                runs += 1;
                if let Some(session) = row["session_id"]
                    .as_str()
                    .or_else(|| row["session"].as_str())
                {
                    sessions.insert(session.into());
                }
            }
            _ => {}
        }
    }
    Ok((runs, ready, sessions))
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
