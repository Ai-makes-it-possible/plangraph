//! The root filesystem above 85% used, with the largest directories disk hygiene measured there.
use super::{operational::sources::spawn_state, Context, Observation, Severity, Signal};
use pg_worker_core::{disk_runtime::DiskSpace, work_disks::below_high_water};
use serde_json::{json, Value};
use std::path::Path;

pub(in crate::oversight) const ID: &str = "disk.used";
const NAMED: usize = 5;

/// The directories of `device` in the watermarks that `pg-disk-hygiene` writes, largest first.
fn consumers(ctx: &Context<'_>, device: u64) -> Result<Vec<(String, u64)>, String> {
    let path = spawn_state(ctx, None).join("disk-watermarks.json");
    let Some(bytes) = ctx.probe.read_file(&path)? else {
        return Ok(Vec::new());
    };
    let marks: Value =
        serde_json::from_slice(&bytes).map_err(|_| "disk watermarks are unreadable")?;
    let mut rows: Vec<_> = marks[device.to_string()]["directories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row["path"].as_str()?.to_owned(), row["bytes"].as_u64()?)))
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows.truncate(NAMED);
    Ok(rows)
}

/// Alarm once while the root filesystem stays above the high-water mark.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let root = Path::new("/");
    let disk = ctx.probe.statvfs(root)?;
    if disk.total == 0 {
        return Err("disk probe returned zero capacity".into());
    }
    let space = DiskSpace {
        free: disk.free,
        total: disk.total,
    };
    let mut blind = None;
    let signal = (!below_high_water(space)).then(|| {
        let used = 100 - u128::from(disk.free) * 100 / u128::from(disk.total);
        let device = ctx.probe.stat(root).ok().flatten().map(|meta| meta.id.0);
        let rows = device
            .map_or_else(|| Ok(Vec::new()), |device| consumers(ctx, device))
            .unwrap_or_else(|error| {
                blind = Some(error);
                Vec::new()
            });
        let named: Vec<_> = rows
            .iter()
            .map(|(path, bytes)| format!("{path} {} GiB", bytes >> 30))
            .collect();
        let named = if named.is_empty() {
            "consumers not measured".into()
        } else {
            format!("largest: {}", named.join(", "))
        };
        let mut signal = Signal::new(
            "",
            Severity::Urgent,
            &format!("root filesystem {used}% used; {named}"),
        );
        signal.evidence = json!({"used_percent":used as u64, "free_bytes":disk.free,
            "consumers":rows});
        signal
    });
    Ok(Observation {
        signals: signal.into_iter().collect(),
        data: Value::Null,
        complete: true,
        blind,
    })
}

#[cfg(test)]
#[path = "disk_used_tests.rs"]
mod tests;
