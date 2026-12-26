//! The dispatch shadow consumes site readings and completed native runs, without mutating either.
use super::{learn::CompletedRun, reading::MAX_AGE_S, Request, RunClass};
use crate::{
    hosts::{HostRegistry, Role},
    run::{
        record::valid_run_id,
        record_file::{read_json, ReadError},
    },
};
use serde_json::Value;
use std::{fs, path::Path};

/// Load and prepare the same role-specific request for both observing dispatchers.
pub fn read(
    state: &Path,
    role: &str,
    now: u64,
    registry: impl FnOnce() -> Result<HostRegistry, String>,
) -> Result<Option<Request>, String> {
    let Some(class) = role_class(role) else {
        return Ok(None);
    };
    let value = match read_json(&state.join("placement-shadow").join(format!("{role}.json"))) {
        Ok(value) => value,
        Err(ReadError::Missing) => return Ok(None),
        Err(ReadError::Invalid) => return Err("invalid placement readings file".into()),
    };
    let mut request: Request =
        serde_json::from_value(value).map_err(|_| "invalid placement readings request")?;
    if request.class != class {
        return Err("placement readings class does not match route".into());
    }
    let registry = registry()?;
    request.now = now;
    request.hosts.retain_mut(|reading| {
        let Some(host) = registry.resolve(&reading.host).filter(|host| {
            host.id == reading.host
                && !host.inventory_only()
                && (class != RunClass::Writer || host.roles.contains(&Role::Implement))
        }) else {
            return false;
        };
        reading.host_class = host.class;
        reading.mem_floor_mb = reading.mem_floor_mb.max(host.caps.mem_floor_mb);
        if class == RunClass::Writer {
            reading.placement_open &= host.caps.max_writers > 0;
        }
        reading.apply_worker_hold(state);
        true
    });
    request.completed_runs = completed_runs(state, &registry, class);
    Ok(Some(request))
}

/// Leave admission to this host's own gates when its reply and the rest of the sweep have expired.
pub fn expired_for_local(request: &Request, local_id: &str) -> bool {
    let local_answered = request.hosts.iter().any(|reading| {
        reading.host == local_id
            && reading.reachable
            && reading.ts != 0
            && reading.placement_open
            && reading.probe_error.is_none()
    });
    local_answered
        && request
            .hosts
            .iter()
            .all(|reading| request.now.saturating_sub(reading.ts) > MAX_AGE_S)
}

/// Learn from durable completed records without reconciling live supervisor state.
fn completed_runs(state: &Path, registry: &HostRegistry, class: RunClass) -> Vec<CompletedRun> {
    let mut runs: Vec<_> = fs::read_dir(state.join("runs"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let id = entry.file_name();
            let id = id.to_str().filter(|id| valid_run_id(id))?;
            if !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let record = read_json(&entry.path().join("record.json")).ok()?;
            if record["run_id"] != id {
                return None;
            }
            Some((entry.path(), completed_run(&record, registry, class)?))
        })
        .collect();
    runs.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    runs.into_iter().map(|(_, run)| run).collect()
}

/// Convert a measured completed run into a sample of demand for its host class.
fn completed_run(record: &Value, registry: &HostRegistry, class: RunClass) -> Option<CompletedRun> {
    if record["status"] != "completed" {
        return None;
    }
    let recorded_class = match record.get("run_class") {
        Some(value) => serde_json::from_value(value.clone()).ok()?,
        None => role_class(record["role"].as_str()?)?,
    };
    if recorded_class != class {
        return None;
    }
    let started = record["started"].as_f64()?;
    let ended = record["ended"].as_f64()?;
    if started < 0.0 || ended <= started {
        return None;
    }
    Some(CompletedRun {
        class,
        host_class: registry.resolve(record["host"].as_str()?)?.class,
        ended_at: ended as u64,
        peak_rss_mb: record["peak_rss_mb"].as_u64()?,
        cpu_seconds: record["cpu_seconds"].as_f64()?,
        wall_s: ended - started,
    })
}

/// Interpret the native router's role names in both the request and older run records.
fn role_class(role: &str) -> Option<RunClass> {
    match role {
        "implement" => Some(RunClass::Writer),
        "review" => Some(RunClass::Reviewer),
        "research" => Some(RunClass::Research),
        "orchestrate" => Some(RunClass::SessionOrchestrate),
        _ => None,
    }
}
