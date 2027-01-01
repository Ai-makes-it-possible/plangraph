//! Cargo and rustc stopped for lack of disk space for longer than ten minutes.
use super::{operational::sources::spawn_state, Context, Observation, Severity, Signal};
use serde_json::{json, Value};

pub(in crate::oversight) const ID: &str = "disk.builds-held";
/// A hold this long is no pause between two samples.
const HELD: i64 = 600;
/// The pressure timer samples every 20 seconds; an older reading says nothing about now.
const FRESH: i64 = 120;

/// Alarm while the pressure timer's own record shows a build stopped for longer than ten minutes.
/// The record is read on the host that holds the builds, so the alarm needs no mail transport.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let path = spawn_state(ctx, None).join("disk-build-pressure.json");
    let Some(bytes) = ctx.probe.read_file(&path)? else {
        return Ok(Observation {
            signals: Vec::new(),
            data: Value::Null,
            complete: true,
            blind: None,
        });
    };
    let record: Value =
        serde_json::from_slice(&bytes).map_err(|_| "the disk pressure record is unreadable")?;
    let stopped = &record["stopped_builds"];
    let signal = stopped["last_at"]
        .as_i64()
        .filter(|at| ctx.now.saturating_sub(*at) <= FRESH)
        .and_then(|at| {
            let held: Vec<i64> = stopped["since"]
                .as_object()?
                .values()
                .filter_map(Value::as_i64)
                .map(|since| at.saturating_sub(since))
                .filter(|age| *age > HELD)
                .collect();
            let longest = held.iter().copied().max()?;
            let mut signal = Signal::new(
                "builds",
                Severity::Urgent,
                &format!(
                    "{} builds stopped for lack of disk space, the oldest for {} minutes",
                    held.len(),
                    longest / 60
                ),
            );
            signal.evidence = json!({"builds": held.len(), "longest_seconds": longest});
            Some(signal)
        });
    Ok(Observation {
        signals: signal.into_iter().collect(),
        data: Value::Null,
        complete: true,
        blind: None,
    })
}

#[cfg(test)]
#[path = "disk_builds_held_tests.rs"]
mod tests;
