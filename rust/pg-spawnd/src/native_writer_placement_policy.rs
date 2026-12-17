//! Rank candidates that already passed the spawn adapter's admission checks.
use pg_worker_core::host_probe::{load_per_cpu, placement_pressure, MAX_LOAD_PER_CPU};
use serde_json::{json, Map, Value};
use std::cmp::Ordering;

/// Preserve the readiness fields that feed remote launch admission.
pub(super) fn readiness(record: &Value) -> Value {
    let fields = [
        "ok",
        "live_runs",
        "mem_available_mb",
        "disk_free_gb",
        "fresh",
        "sandbox_ok",
        "sandbox_error",
        "run_root_ok",
        "target_dir_ok",
        "served_legs",
        "served_legs_checked_at",
        "live_native_writers",
        "writer_cores",
        "mem_total_mb",
        "load1",
    ];
    Value::Object(
        fields
            .into_iter()
            .map(|key| (key.to_owned(), record[key].clone()))
            .collect::<Map<_, _>>(),
    )
}

#[derive(Clone, Copy)]
struct Pressure {
    load: f64,
    cores: usize,
    writers: usize,
}

impl Pressure {
    /// Decode the remote readiness sample, including older integer occupancy records.
    fn readiness(row: &Value) -> Option<Self> {
        let cores = usize::try_from(row[1].as_u64()?).ok()?;
        let load = load_per_cpu(row[0].as_str()?.parse().ok(), cores)?;
        let writers = row[2]
            .as_array()
            .map(Vec::len)
            .or_else(|| usize::try_from(row[2].as_u64()?).ok())
            .unwrap_or_default();
        Some(Self {
            load,
            cores,
            writers,
        })
    }

    /// Sample the origin only when it is a candidate against measured remotes.
    fn local() -> Option<Self> {
        let probe = pg_worker_core::host_probe::probe("local").ok()?;
        Some(Self {
            load: load_per_cpu(probe.load1, probe.cpus)?,
            cores: probe.cpus,
            writers: super::local_writer_count().unwrap_or_default(),
        })
    }
}

type Candidate = (bool, i64, i64, Option<String>);

/// Move saturated hosts behind admitted hosts. Within each tier keep fallback order.
fn admission_order(fallback: bool, pressure: Option<Pressure>) -> (bool, bool, bool) {
    (
        pressure.is_some_and(|sample| sample.load >= MAX_LOAD_PER_CPU),
        fallback,
        pressure.is_none(),
    )
}

/// Apply the same projected CPU score as fast-check placement before RAM and host order.
fn compare(
    (left, left_pressure): &(Candidate, Option<Pressure>),
    (right, right_pressure): &(Candidate, Option<Pressure>),
) -> Ordering {
    admission_order(left.0, *left_pressure)
        .cmp(&admission_order(right.0, *right_pressure))
        .then_with(|| match (left_pressure, right_pressure) {
            (Some(a), Some(b)) => placement_pressure(a.load, a.cores, a.writers)
                .total_cmp(&placement_pressure(b.load, b.cores, b.writers)),
            _ => Ordering::Equal,
        })
        .then_with(|| left.cmp(right))
}

/// Return the chosen host and the reason recorded by the spawn adapter.
pub(super) fn choose(request: &Value) -> Result<Value, String> {
    let candidates: Vec<Candidate> = serde_json::from_value(request["candidates"].clone())
        .map_err(|error| format!("invalid placement candidates: {error}"))?;
    let pressure = &request["pressure"];
    let measured = pressure
        .as_object()
        .is_some_and(|rows| rows.values().any(|row| Pressure::readiness(row).is_some()));
    let ((fallback, neg_headroom, _, host), sample) = candidates
        .into_iter()
        .map(|candidate| {
            let sample = match candidate.3.as_deref() {
                Some(name) => Pressure::readiness(&pressure[name]),
                None if measured => Pressure::local(),
                None => None,
            };
            (candidate, sample)
        })
        .min_by(compare)
        .ok_or("no admitted placement candidate")?;
    let prefix = if fallback { "fallback: " } else { "" };
    let reason = if let Some(sample) = sample {
        let busy = if sample.load >= MAX_LOAD_PER_CPU {
            "host_busy fallback: "
        } else {
            ""
        };
        format!(
            "{prefix}{busy}load {:.2}/core, {:.3} writers/core, {} MB above memory floor",
            sample.load,
            sample.writers as f64 / sample.cores as f64,
            -neg_headroom
        )
    } else if request["compare_local"] == true {
        format!("{prefix}{} MB above memory floor", -neg_headroom)
    } else if request["remote_first"] == true {
        "remote_most_free_ram".into()
    } else {
        return Ok(json!([host, request["local_reason"]]));
    };
    Ok(json!([host, reason]))
}
