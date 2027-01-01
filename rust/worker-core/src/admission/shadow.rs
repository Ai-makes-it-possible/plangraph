//! The dispatch shadow consumes site readings and completed native runs, without mutating either.
use super::{host_ready_age, learn::CompletedRun, Demand, HostReading, Request, RunClass};
use crate::{
    hosts::{HostRegistry, Role},
    run::{
        record::valid_run_id,
        record_file::{read_json, ReadError},
    },
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Both readers and the collector use one file per admission role.
fn path(state: &Path, role: &str) -> PathBuf {
    state.join("placement-shadow").join(format!("{role}.json"))
}

/// Publish only measurements and the seed demand. Readers supply their own time and run history.
pub fn write_writer(
    state: &Path,
    now: u64,
    demand: Demand,
    hosts: &[HostReading],
) -> io::Result<()> {
    write_writer_checked(state, now, demand, hosts, &|| Ok(()))
}

/// Write the shared request and allow a final evidence check before the atomic rename.
pub(crate) fn write_writer_checked(
    state: &Path,
    now: u64,
    demand: Demand,
    hosts: &[impl serde::Serialize],
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let value =
        serde_json::json!({"now":now,"class":RunClass::Writer,"demand":demand,"hosts":hosts});
    crate::run::record_io::atomic_write_private_checked(
        &path(state, "implement"),
        &serde_json::to_vec(&value)?,
        check,
    )
}

/// Load and prepare the same role-specific request for both observing dispatchers.
pub fn read(
    state: &Path,
    role: &str,
    now: u64,
    registry: impl FnOnce() -> Result<HostRegistry, String>,
) -> Result<Option<Request>, String> {
    read_with(
        state,
        role,
        registry,
        |source| Ok((decode(source)?, ())),
        |request, ()| {
            request.now = now;
            Ok(())
        },
    )
}

/// Prepare the feeder's request using the original readiness precision and a clock
/// read after loading the shared snapshot and the completed-run history.
pub fn read_for_feeder(
    state: &Path,
    registry: impl FnOnce() -> Result<HostRegistry, String>,
    clock: impl FnOnce() -> DateTime<Utc>,
) -> Result<Option<Request>, String> {
    read_with(
        state,
        "implement",
        registry,
        decode_for_feeder,
        |request, fractions| {
            let now = clock();
            request.now = u64::try_from(now.timestamp()).map_err(|_| "invalid placement time")?;
            for (host, nanos) in request.hosts.iter_mut().zip(fractions) {
                if let (None, Some(ready)) = (&host.readiness_refusal, &host.capabilities) {
                    host.readiness_refusal = nanos
                        .ok_or_else(|| INVALID_READY_TIME.to_owned())
                        .and_then(|nanos| precise_readiness(now, ready.checked_at, nanos))
                        .err();
                }
            }
            Ok(())
        },
    )
}

const INVALID_READY_TIME: &str = "invalid host-ready checked_at";

/// Decode the shared request schema.
fn decode(source: Value) -> Result<Request, String> {
    serde_json::from_value(source).map_err(|_| "invalid placement readings request".into())
}

/// Decode fractions independently so a malformed fraction refuses just its own host.
fn decode_for_feeder(mut source: Value) -> Result<(Request, Vec<Option<u32>>), String> {
    let rows = source
        .get_mut("hosts")
        .and_then(Value::as_array_mut)
        .ok_or("invalid placement readings request")?;
    let fractions = rows
        .iter_mut()
        .map(|row| {
            match row
                .get_mut("capabilities")
                .and_then(Value::as_object_mut)
                .and_then(|ready| ready.remove("checked_at_subsec_nanos"))
            {
                None => Some(0),
                Some(value) => value
                    .as_u64()
                    .filter(|&nanos| nanos < 1_000_000_000)
                    .map(|nanos| nanos as u32),
            }
        })
        .collect();
    Ok((decode(source)?, fractions))
}

/// Apply the existing readiness limit to the ceiling of the exact nonnegative age.
fn precise_readiness(now: DateTime<Utc>, seconds: u64, nanos: u32) -> Result<(), String> {
    let checked_at = i64::try_from(seconds)
        .ok()
        .and_then(|seconds| DateTime::from_timestamp(seconds, nanos))
        .ok_or(INVALID_READY_TIME)?;
    let age = now
        .signed_duration_since(checked_at)
        .to_std()
        .map_err(|_| "unknown: future readiness".to_owned())?;
    host_ready_age(age.as_secs() + u64::from(age.subsec_nanos() != 0), 0)
}

/// Load one snapshot and allow its consumer to prepare time-dependent evidence before scoping.
fn read_with<T>(
    state: &Path,
    role: &str,
    registry: impl FnOnce() -> Result<HostRegistry, String>,
    decode: impl FnOnce(Value) -> Result<(Request, T), String>,
    prepare: impl FnOnce(&mut Request, T) -> Result<(), String>,
) -> Result<Option<Request>, String> {
    let Some(class) = role_class(role) else {
        return Ok(None);
    };
    let value = match read_json(&path(state, role)) {
        Ok(value) => value,
        Err(ReadError::Missing) => return Ok(None),
        Err(ReadError::Invalid) => return Err("invalid placement readings file".into()),
    };
    let (mut request, metadata) = decode(value)?;
    if request.class != class {
        return Err("placement readings class does not match route".into());
    }
    let registry = registry()?;
    request.completed_runs = completed_runs(state, &registry, class);
    prepare(&mut request, metadata)?;
    request.hosts.retain_mut(|reading| {
        let Some(host) = registry.resolve(&reading.host).filter(|host| {
            host.id == reading.host
                && (class != RunClass::Writer || host.roles.contains(&Role::Implement))
        }) else {
            return false;
        };
        reading.host_class = host.class;
        reading.mem_floor_mb = reading.mem_floor_mb.max(host.caps.mem_floor_mb);
        if class == RunClass::Writer {
            reading.apply_writer_capacity(host.writer_capacity());
        }
        true
    });
    Ok(Some(request))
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
