use super::{Context, Observation};
#[cfg(any(target_os = "linux", test))]
use {
    crate::oversight::finding::{Severity, Signal},
    serde::{Deserialize, Serialize},
    serde_json::json,
};

#[cfg(target_os = "linux")]
use {
    serde_json::Value,
    std::{
        collections::{BTreeMap, BTreeSet},
        path::PathBuf,
    },
};

#[cfg(any(target_os = "linux", test))]
const GIB: u64 = 1 << 30;
#[cfg(target_os = "linux")]
const RING: usize = 12;

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Sample {
    pub at: i64,
    pub bytes: u64,
}

/// Evaluate the configured Linux disk check.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    #[cfg(target_os = "linux")]
    {
        linux(ctx)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = ctx;
        Err("configured disk checks require Linux".into())
    }
}

#[cfg(target_os = "linux")]
/// Read filesystem capacity and directory growth samples.
fn linux(ctx: &Context<'_>) -> Result<Observation, String> {
    let mounts: BTreeSet<_> = pg_worker_core::work_disks::configured_mounts()
        .into_iter()
        .chain(std::iter::once(ctx.home.to_owned()))
        .collect();
    let mut signals = vec![];
    if ctx.check.id == "disk.free" {
        for mount in mounts {
            let free = ctx.probe.statvfs(&mount)?;
            if free.total == 0 {
                return Err("disk probe returned zero capacity".into());
            }
            signals.extend(low_space(
                &mount.to_string_lossy(),
                ctx.host,
                free.free,
                ctx.check.limit as u64,
                ctx.check.urgent as u64,
            ));
        }
        return Ok(Observation {
            blind: None,
            signals,
            data: Value::Null,
            complete: true,
        });
    }
    let previous: BTreeMap<String, Vec<Sample>> = if ctx.prior.is_null() {
        BTreeMap::new()
    } else {
        serde_json::from_value(ctx.prior.clone()).map_err(|_| "invalid disk sample history")?
    };
    let floor = ctx
        .config
        .check
        .iter()
        .find(|row| row.id == "disk.free")
        .map_or(5 * GIB, |row| row.limit as u64);
    let worktrees = pg_worker_core::work_disks::configured_roots()
        .chain(std::env::var_os("PG_WORKTREES").map(PathBuf::from));
    let mut shared =
        pg_worker_core::cargo_cache::shared_cache_roots().map_err(|e| e.to_string())?;
    if let Some(paths) = std::env::var_os(pg_worker_core::cargo_build_target::BUILD_MOUNTS) {
        shared.extend(
            std::env::split_paths(&paths).map(|mount| mount.join("plangraph/cargo-target")),
        );
    }
    let scratch = [
        std::env::temp_dir(),
        PathBuf::from("/tmp"),
        PathBuf::from("/dev/shm"),
    ];
    let roots = pg_worker_core::disk_watermark::configured_paths(worktrees, &shared, &scratch);
    let mut crash: BTreeSet<_> = std::env::var_os("PLANGRAPH_CRASH_DUMP_DIRS")
        .iter()
        .flat_map(std::env::split_paths)
        .collect();
    crash.insert(PathBuf::from("/var/lib/systemd/coredump"));
    let mut next = BTreeMap::new();
    for mount in mounts {
        let free = ctx.probe.statvfs(&mount)?.free;
        let name = mount.to_string_lossy();
        let key = format!("free:{name}");
        let series = append(&previous, &key, ctx.now, free);
        if let Some(mut signal) =
            projected(&name, &series, floor, ctx.check.limit, ctx.check.urgent)
        {
            signal.key = Some(format!("disk.growth:{name}:free:{}", ctx.host));
            signals.push(signal);
        }
        next.insert(key, series);
    }
    let mut measured = BTreeSet::new();
    let mut blind = None;
    for root in roots.into_iter().chain(crash.iter().cloned()) {
        if !measured.insert(root.clone()) || ctx.probe.stat(&root)?.is_none() {
            continue;
        }
        let root_name = root.to_str().ok_or("disk measurement root is not UTF-8")?;
        let key = format!("root:{root_name}");
        let out = ctx.probe.run(
            "du",
            &[
                "--summarize",
                "--one-file-system",
                "--block-size=1",
                "--",
                root_name,
            ],
        );
        let Ok(out) = out.and_then(|out| {
            if out.code == Some(0) {
                Ok(out)
            } else {
                Err("du failed".into())
            }
        }) else {
            // A partial du total would distort the growth slope on later ticks.
            if let Some(series) = previous.get(&key) {
                next.insert(key, series.clone());
            }
            blind = Some("cannot measure a configured disk root".into());
            continue;
        };
        let bytes = out
            .stdout
            .split_whitespace()
            .next()
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or("invalid disk root size")?;
        let disk = ctx.probe.statvfs(&root)?;
        let series = append(&previous, &key, ctx.now, bytes);
        if let Some(mut signal) = growth(
            root_name,
            root_name,
            &series,
            disk.free,
            crash.contains(&root),
        ) {
            signal.key = Some(format!("disk.growth:{root_name}:{root_name}:{}", ctx.host));
            signals.push(signal);
        }
        next.insert(key, series);
    }
    Ok(Observation {
        complete: blind.is_none(),
        blind,
        signals,
        data: json!(next),
    })
}

/// Report mounts below the configured free-space thresholds.
#[cfg(any(target_os = "linux", test))]
pub(super) fn low_space(
    mount: &str,
    host: &str,
    free: u64,
    warn: u64,
    urgent: u64,
) -> Option<Signal> {
    if free >= warn {
        return None;
    }
    let severity = if free < urgent {
        Severity::Urgent
    } else {
        Severity::Warn
    };
    let mut signal = Signal::new(
        mount,
        severity,
        "configured filesystem is below its free-space floor",
    );
    signal.key = Some(format!("disk.free:{mount}:{host}"));
    signal.evidence = json!({"mount": mount, "free_bytes": free});
    Some(signal)
}

/// Keep a bounded time series with one sample per observation time.
#[cfg(target_os = "linux")]
fn append(
    previous: &BTreeMap<String, Vec<Sample>>,
    key: &str,
    now: i64,
    bytes: u64,
) -> Vec<Sample> {
    let mut series = previous.get(key).cloned().unwrap_or_default();
    series.retain(|sample| sample.at < now);
    let old = series.len().saturating_sub(RING - 1);
    series.drain(..old);
    series.push(Sample { at: now, bytes });
    series
}

/// Estimate bytes per hour from time-ordered samples.
#[cfg(any(target_os = "linux", test))]
fn slope(samples: &[Sample]) -> Option<f64> {
    let first = samples.first()?.at;
    let n = samples.len() as f64;
    let (mut x, mut y, mut xx, mut xy) = (0.0, 0.0, 0.0, 0.0);
    for sample in samples {
        let hour = sample.at.saturating_sub(first) as f64 / 3600.0;
        let size = sample.bytes as f64;
        x += hour;
        y += size;
        xx += hour * hour;
        xy += hour * size;
    }
    let divisor = n * xx - x * x;
    (divisor > 0.0).then(|| (n * xy - x * y) / divisor)
}

/// Report projected time to the configured free-space floor.
#[cfg(target_os = "linux")]
fn projected(
    mount: &str,
    samples: &[Sample],
    floor: u64,
    warn: i64,
    urgent: i64,
) -> Option<Signal> {
    let burn = -slope(samples)?;
    if burn <= 0.0 {
        return None;
    }
    let free = samples.last()?.bytes;
    let hours = free.saturating_sub(floor) as f64 / burn;
    if hours >= warn as f64 {
        return None;
    }
    let severity = if hours < urgent as f64 {
        Severity::Urgent
    } else {
        Severity::Warn
    };
    let mut signal = Signal::new(
        mount,
        severity,
        &format!(
            "projected {:.1} hours to the filesystem free-space floor",
            hours
        ),
    );
    signal.evidence =
        json!({"mount": mount, "free_bytes": free, "hours": hours, "burn_bytes_per_hour": burn});
    Some(signal)
}

/// Report sustained directory growth and large crash dumps.
#[cfg(any(target_os = "linux", test))]
pub(super) fn growth(
    root: &str,
    id: &str,
    samples: &[Sample],
    free: u64,
    crash: bool,
) -> Option<Signal> {
    let size = samples.last()?.bytes;
    let rates: Vec<_> = samples.windows(2).rev().take(3).filter_map(slope).collect();
    let fast = rates.len() == 3 && rates.iter().all(|rate| *rate > (2 * GIB) as f64);
    if !fast && !(crash && size > GIB) {
        return None;
    }
    let mut signal = Signal::new(
        id,
        Severity::Warn,
        if crash && size > GIB {
            "crash-dump storage exceeds one GiB"
        } else {
            "directory grew by more than two GiB per hour in three samples"
        },
    );
    signal.evidence =
        json!({"directory": root, "bytes": size, "free_bytes": free, "recent_rates": rates});
    Some(signal)
}
