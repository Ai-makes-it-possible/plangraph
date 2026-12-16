//! Detect an unused worker while another worker is at its writer limit.
use crate::oversight::inbox::{entries, read_json};
use pg_worker_core::{host_profile::HostProfile, hosts::HostRegistry};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

const READY_MAX_AGE: i64 = 600;

struct Sample {
    host: String,
    at: i64,
    live_runs: u64,
    writers: u64,
    places: u64,
}

/// Observe fresh readiness using the same profile ceiling the native writer dispatcher sees.
pub(super) fn observe(
    home: &Path,
    repo: &Path,
    host_ready: &Path,
    starts: &BTreeMap<String, i64>,
    prior: &Value,
    now: i64,
) -> Result<BTreeMap<String, Value>, String> {
    let registry = home.join(".config/plangraph/hosts.json");
    if !registry.try_exists().map_err(|error| error.to_string())? {
        return Ok(BTreeMap::new());
    }
    let registry = HostRegistry::load(&registry).map_err(|error| error.to_string())?;
    let mut samples = Vec::new();
    for path in entries(host_ready, false)? {
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(host) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(entry) = registry.hosts.iter().find(|row| row.id == host) else {
            continue;
        };
        if entry.orchestration_only || !(entry.remote_placement || entry.id == registry.self_host) {
            continue;
        }
        let Some(row) = read_json::<Value>(&path)? else {
            continue;
        };
        let Some(at) = row["checked_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.timestamp())
        else {
            continue;
        };
        if row["ok"] != true
            || row["host"] != host
            || !(0..=READY_MAX_AGE).contains(&now.saturating_sub(at))
        {
            continue;
        }
        let (Some(live_runs), Some(writers)) = (
            row["live_runs"].as_u64(),
            row["live_native_writers"]
                .as_array()
                .map(|rows| rows.len() as u64),
        ) else {
            continue;
        };
        let profile = HostProfile::path_in(repo, host);
        let places = if profile.try_exists().map_err(|error| error.to_string())? {
            HostProfile::load(&profile)?.writer_limit().map(u64::from)
        } else {
            None
        };
        if let Some(places) = places.or(entry.writer_places).filter(|places| *places > 0) {
            samples.push(Sample {
                host: host.to_owned(),
                at,
                live_runs,
                writers,
                places,
            });
        }
    }
    let Some(loaded) = samples
        .iter()
        .filter(|row| row.writers >= row.places)
        .min_by_key(|row| &row.host)
    else {
        return Ok(BTreeMap::new());
    };
    Ok(samples.iter().filter(|row| row.live_runs == 0 && row.writers == 0).map(|row| {
        let old = &prior[&row.host];
        let since = old["at"].as_i64()
            .filter(|at| (0..=READY_MAX_AGE).contains(&row.at.saturating_sub(*at)))
            .and_then(|_| old["since"].as_i64())
            .unwrap_or(row.at)
            .max(starts.get(&row.host).copied().unwrap_or_default());
        (row.host.clone(), json!({"at":row.at,"since":since,"ready":true,"free":row.places,"host":row.host,"loaded_host":loaded.host}))
    }).collect())
}
