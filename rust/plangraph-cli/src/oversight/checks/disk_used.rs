//! The root filesystem above 85% used, with the largest directories disk hygiene measured there.
use super::{operational::sources::spawn_state, Context, Observation, Severity, Signal};
use pg_worker_core::{disk_runtime::DiskSpace, work_disks::below_high_water};
use serde_json::{json, Value};
use std::path::Path;

pub(in crate::oversight) const ID: &str = "disk.used";
const NAMED: usize = 5;
/// `pg-disk-hygiene` measures a full filesystem every half hour; older rows are not this state.
const FRESH: i64 = 2 * 3600;
/// The characters of a signal summary.
const SUMMARY: usize = 200;

/// The directories of `device` in the watermarks that `pg-disk-hygiene` writes, largest first.
fn consumers(ctx: &Context<'_>, device: u64) -> Result<Vec<(String, u64)>, String> {
    let path = spawn_state(ctx, None).join("disk-watermarks.json");
    let Some(bytes) = ctx.probe.read_file(&path)? else {
        return Ok(Vec::new());
    };
    let marks: Value =
        serde_json::from_slice(&bytes).map_err(|_| "disk watermarks are unreadable")?;
    let entry = &marks[device.to_string()];
    let measured = entry["measured_at"].as_i64();
    if measured.is_none_or(|at| ctx.now.saturating_sub(at) > FRESH) {
        return Ok(Vec::new());
    }
    let mut rows: Vec<_> = entry["directories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row["path"].as_str()?.to_owned(), row["bytes"].as_u64()?)))
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows.truncate(NAMED);
    Ok(rows)
}

/// Name every consumer within the summary's room, keeping the end of a long path.
fn summary(used: u128, rows: &[(String, u64)]) -> String {
    let head = format!("root filesystem {used}% used; ");
    if rows.is_empty() {
        return format!("{head}consumers not measured");
    }
    let head = format!("{head}largest: ");
    let sizes: Vec<_> = rows
        .iter()
        .map(|(_, bytes)| format!(" {} GiB", bytes >> 30))
        .collect();
    let fixed = head.len() + sizes.iter().map(|size| size.len() + 2).sum::<usize>();
    let room = SUMMARY.saturating_sub(fixed) / rows.len();
    let named: Vec<_> = rows
        .iter()
        .zip(sizes)
        .map(|((path, _), size)| {
            let extra = path.chars().count().saturating_sub(room);
            if extra == 0 {
                return format!("{path}{size}");
            }
            let end: String = path.chars().skip(extra + 2).collect();
            format!("..{end}{size}")
        })
        .collect();
    format!("{head}{}", named.join(", "))
}

/// Alarm once while the root filesystem stays above the high-water mark, and once more when its
/// consumers are first measured after a bare alarm.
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
    let mut data = Value::Null;
    let signal = (!below_high_water(space)).then(|| {
        let used = 100 - u128::from(disk.free) * 100 / u128::from(disk.total);
        let device = ctx.probe.stat(root).ok().flatten().map(|meta| meta.id.0);
        let rows = device
            .map_or_else(|| Ok(Vec::new()), |device| consumers(ctx, device))
            .unwrap_or_else(|error| {
                blind = Some(error);
                Vec::new()
            });
        // Delivery sends a finding once, so the measured alarm has its own subject.
        let named = !rows.is_empty() || ctx.prior["named"] == true;
        data = json!({"named":named});
        let mut signal = Signal::new(
            if named { "root" } else { "root-unmeasured" },
            Severity::Urgent,
            &summary(used, &rows),
        );
        signal.evidence = json!({"used_percent":used as u64, "free_bytes":disk.free,
            "consumers":rows});
        signal
    });
    Ok(Observation {
        signals: signal.into_iter().collect(),
        data,
        complete: true,
        blind,
    })
}

#[cfg(test)]
#[path = "disk_used_tests.rs"]
mod tests;
