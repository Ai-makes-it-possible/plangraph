//! Native writers refused for disk although the named filesystem has room.
use super::{always_failing::records, friction, Context, Observation, Severity, Signal};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub(in crate::oversight) const ID: &str = "disk.refusals";
const HOUR: i64 = 3600;
const EVENTS: usize = 3;
const AMPLE_BYTES: u64 = 20_000_000_000;

/// The path in the native writer's refusal, which may hold spaces, and the device it was on.
fn refused_path(reason: &str) -> Option<(&str, Option<u64>)> {
    let (_, rest) = reason.split_once("disk_low: need ")?;
    let (_, rest) = rest.split_once(" GiB free at ")?;
    let (path, bytes) = rest.rsplit_once("; available_bytes=")?;
    let device = bytes.split_once("; device=").and_then(|(_, device)| {
        let digits = device.split(|other: char| !other.is_ascii_digit()).next();
        digits?.parse().ok()
    });
    bytes
        .starts_with(|first: char| first.is_ascii_digit())
        .then_some((path, device))
}

type Refusal = (String, Option<u64>);

/// The paths of the distinct turns this host refused in the last hour.
fn refusals(now: i64, rows: &[Value]) -> BTreeMap<(String, i64), Refusal> {
    rows.iter()
        .filter(|row| {
            row["ended"]
                .as_f64()
                .is_some_and(|at| (0..=HOUR).contains(&now.saturating_sub(at as i64)))
        })
        .filter_map(|row| {
            let (path, device) = refused_path(friction::recorded_reason(row)?)?;
            let turn = row["resume_number"].as_i64().unwrap_or(0);
            Some((
                (row["run_id"].as_str()?.to_owned(), turn),
                (path.to_owned(), device),
            ))
        })
        .collect()
}

/// Alarm for each filesystem with three refusals an hour and a fresh ample reading.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let (mut rows, mut coverage) = records::run_records(ctx)?;
    match records::published_runs(ctx, ctx.now - HOUR) {
        Ok(published) => rows.extend(published),
        Err(error) => coverage = coverage.or(Some(error)),
    }
    let mut paths = BTreeMap::<Refusal, usize>::new();
    for refusal in refusals(ctx.now, &rows).into_values() {
        *paths.entry(refusal).or_default() += 1;
    }
    let mut devices = BTreeMap::<u64, (usize, String, u64)>::new();
    let mut unknown = 0;
    let total: usize = paths.values().sum();
    for ((path, refused_on), count) in paths {
        let file = Path::new(&path);
        let read = ctx
            .probe
            .stat(file)
            .ok()
            .flatten()
            // A vanished mount leaves its directory on another filesystem.
            .filter(|meta| refused_on.is_none_or(|device| device == meta.id.0))
            .zip(ctx.probe.statvfs(file).ok());
        match read {
            Some((meta, disk)) => {
                let device = devices.entry(meta.id.0).or_insert((0, path, disk.free));
                device.0 += count;
                device.2 = device.2.min(disk.free);
            }
            None => unknown += count,
        }
    }
    let signals = devices
        .into_iter()
        .filter(|(_, (count, _, free))| *count >= EVENTS && *free > AMPLE_BYTES)
        .map(|(device, (count, path, free))| {
            let mut signal = Signal::new(
                &format!("device-{device}"),
                Severity::Urgent,
                &format!(
                    "{count} writers refused disk_low within an hour although {path} has {} GB free",
                    free / 1_000_000_000
                ),
            );
            signal.window_count = Some(count as u64);
            signal.evidence = json!({"path":path, "refusals":count, "free_bytes":free});
            signal
        })
        .collect();
    // With enough refusals for an alarm, one unread path keeps an open finding open.
    let gaps = coverage
        .into_iter()
        .chain(
            (unknown > 0 && total >= EVENTS)
                .then(|| format!("{unknown} disk_low refusals name a path that cannot be read")),
        )
        .collect::<Vec<_>>();
    Ok(Observation {
        signals,
        data: Value::Null,
        complete: gaps.is_empty(),
        blind: (!gaps.is_empty()).then(|| gaps.join(" | ")),
    })
}

#[cfg(test)]
#[path = "disk_refusals_tests.rs"]
mod tests;
