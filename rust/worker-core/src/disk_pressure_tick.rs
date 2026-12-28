//! Lightweight systemd tick, separate from the potentially long reclamation pass.
use crate::{
    automatic_reap, cargo_build_target, cleanup_policy, disk_hygiene_drive, disk_pressure,
    disk_runtime, host_command, work_disks,
};
use disk_runtime::DiskSpace;
use std::{
    collections::BTreeMap,
    env, fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, UNIX_EPOCH},
};

/// Measure known work filesystems and request hygiene whenever they need space.
pub fn tick() -> io::Result<()> {
    let state = cleanup_policy::site_state()?;
    tick_with_limits(&state, disk_pressure::Limits::configured()?)
}

/// Sample and reconcile pressure using thresholds measured in bytes.
pub fn tick_with_limits(state: &Path, limits: disk_pressure::Limits) -> io::Result<()> {
    tick_with_samples(state, limits, &disk_runtime::disk_space)
}

/// Reconcile a tick using the same sampler for inner and outer space.
fn tick_with_samples(
    state: &Path,
    limits: disk_pressure::Limits,
    space: &dyn Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<()> {
    let at = UNIX_EPOCH.elapsed().map_err(io::Error::other)?.as_secs();
    let outer = outer_pressure(space);
    let request = || request_if_due(state, at, request_cleanup);
    let cleanup_percent = cleanup_percent(env::var_os("PG_DISK_CLEANUP_FREE_PERCENT").as_deref());
    let requested = std::cell::Cell::new(false);
    let roots = [PathBuf::from("/"), state.to_path_buf()];
    let env_roots = ["HOME", "PG_REPO", "PG_WORKTREES"]
        .into_iter()
        .filter_map(env::var_os)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let (builds, skipped) = cargo_build_target::inventory();
    let complete = skipped.is_empty();
    let mut work_mounts = work_disks::configured_mounts();
    work_mounts.extend(skipped.iter().map(|row| row.mount.clone()));
    for mount in skipped {
        eprintln!(
            "disk pressure: build mount {} unavailable: {}",
            mount.mount.display(),
            mount.reason.unwrap_or_default()
        );
    }
    let verified = builds
        .into_iter()
        .map(|row| (row.mount, row.device))
        .collect();
    let (writer_roots, settings_error) = automatic_reap::hand_writer_roots_for_sampling();
    let result = tick_with(
        state,
        roots.into_iter().chain(env_roots),
        verified,
        work_mounts,
        writer_roots,
        complete && settings_error.is_none(),
        limits,
        cleanup_percent.as_ref().ok().copied(),
        space,
        || {
            requested.set(true);
            request()
        },
        |roots| {
            let enabled = env::var_os("PG_DISK_PAUSE_BUILDS").is_some_and(|value| value == "1");
            disk_pressure::control_builds(state, &roots, enabled)
        },
    );
    let outer_request = if !requested.get() && !matches!(outer, Ok(false)) {
        request()
    } else {
        Ok(())
    };
    if let Some(error) = settings_error {
        if let Err(tick_error) = result {
            eprintln!("disk pressure: {tick_error}");
        }
        return Err(error);
    }
    result
        .and(outer.map(drop))
        .and(outer_request)
        .and(cleanup_percent.map(drop))
}

/// Read the site threshold for cleanup requests independently of build admission.
fn cleanup_percent(raw: Option<&std::ffi::OsStr>) -> io::Result<u8> {
    match raw {
        None => Ok(15),
        Some(raw) => raw
            .to_str()
            .and_then(|value| value.parse().ok())
            .filter(|value| (1..=99).contains(value))
            .ok_or_else(|| io::Error::other("PG_DISK_CLEANUP_FREE_PERCENT must be in 1..=99")),
    }
}

/// Request the report-producing hygiene pass on outer pressure or an unreadable configured drive.
fn outer_pressure(space: &dyn Fn(&Path) -> io::Result<DiskSpace>) -> io::Result<bool> {
    let mut needed = false;
    let mut failure = None;
    let end = Instant::now() + Duration::from_secs(10);
    for drive in disk_hygiene_drive::configured()? {
        match drive.needs_pass_with(end, &|path| Ok(space(path)?.validate()?.free)) {
            Ok(low) => needed |= low,
            Err(error) => {
                let error = drive.sample_error(error);
                eprintln!("disk pressure: {error}");
                failure.get_or_insert(error);
            }
        }
    }
    failure.map_or(Ok(needed), Err)
}

#[derive(Clone, Copy)]
enum Filesystem {
    Ordinary,
    HandWriter,
    Mountpoint,
    Verified(u64),
}

/// Sample configured boundaries and preserve a hold when a required boundary disappears.
#[allow(clippy::too_many_arguments)]
fn tick_with(
    state: &Path,
    roots: impl IntoIterator<Item = PathBuf>,
    verified: BTreeMap<PathBuf, u64>,
    work_mounts: Vec<PathBuf>,
    writer_roots: Vec<PathBuf>,
    mut complete: bool,
    limits: disk_pressure::Limits,
    cleanup_percent: Option<u8>,
    space: &dyn Fn(&Path) -> io::Result<DiskSpace>,
    request: impl FnOnce() -> io::Result<()>,
    control: impl FnOnce(Vec<PathBuf>) -> io::Result<()>,
) -> io::Result<()> {
    let mut readings: BTreeMap<_, _> = roots
        .into_iter()
        .map(|path| (path, Filesystem::Ordinary))
        .collect();
    readings.extend(
        writer_roots
            .into_iter()
            .map(|path| (path, Filesystem::HandWriter)),
    );
    readings.extend(
        work_mounts
            .into_iter()
            .map(|path| (path, Filesystem::Mountpoint)),
    );
    readings.extend(
        verified
            .into_iter()
            .map(|(path, device)| (path, Filesystem::Verified(device))),
    );
    let mut free = BTreeMap::new();
    let mut pause_roots = Vec::new();
    let mut unavailable_mounts = Vec::<PathBuf>::new();
    for (path, kind) in readings {
        if matches!(kind, Filesystem::Ordinary | Filesystem::HandWriter)
            && unavailable_mounts
                .iter()
                .any(|mount| path.starts_with(mount))
        {
            eprintln!(
                "disk pressure: {} unavailable on missing work mount",
                path.display()
            );
            continue;
        }
        match sample(
            &path,
            kind,
            &mut free,
            disk_pressure::validate_work_mount,
            space,
        ) {
            Ok(()) if !matches!(kind, Filesystem::Ordinary) => {
                if let Ok(root) = path.canonicalize() {
                    pause_roots.push(root);
                }
            }
            Ok(()) => {}
            Err(error) => {
                complete &=
                    error.kind() == io::ErrorKind::NotFound && matches!(kind, Filesystem::Ordinary);
                eprintln!("disk pressure: {} unavailable: {error}", path.display());
                if matches!(kind, Filesystem::Mountpoint | Filesystem::Verified(_)) {
                    unavailable_mounts.push(path);
                }
            }
        }
    }
    let cleanup = reconcile(state, free, limits, complete, cleanup_percent)?
        .then(request)
        .transpose();
    let builds = control(pause_roots);
    cleanup.and(builds)
}

/// Use each disk's measured capacity for cleanup while recording only bytes for build control.
fn reconcile(
    state: &Path,
    spaces: BTreeMap<u64, DiskSpace>,
    limits: disk_pressure::Limits,
    complete: bool,
    cleanup_percent: Option<u8>,
) -> io::Result<bool> {
    let percent_low = cleanup_percent
        .is_some_and(|percent| spaces.values().any(|space| !space.meets_floor(0, percent)));
    let free = spaces
        .into_iter()
        .map(|(id, space)| (id, space.free))
        .collect();
    let at = UNIX_EPOCH.elapsed().map_err(io::Error::other)?.as_secs();
    let snapshot = disk_pressure::record_tick(state, at, free, limits, complete)?;
    let needed = percent_low || snapshot.cleanup_needed();
    println!("disk pressure at={at} cleanup_needed={needed}");
    Ok(needed)
}

/// Use the completion time and credited bytes from the existing hygiene receipt.
fn request_if_due(
    state: &Path,
    at: u64,
    request: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let last = match fs::read(state.join("disk-hygiene.json")) {
        Ok(bytes) => Some(serde_json::from_slice::<serde_json::Value>(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if let Some(last) = last {
        let freed = last["freed_bytes"].as_u64().is_some_and(|bytes| bytes > 0)
            || last["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|device| {
                    device["freed_bytes"]
                        .as_u64()
                        .is_some_and(|bytes| bytes > 0)
                });
        let pause = if freed { 5 * 60 } else { 30 * 60 };
        if last["ts"]
            .as_u64()
            .or_else(|| last["started_at"].as_u64())
            .is_some_and(|finished| at.saturating_sub(finished) < pause)
        {
            return Ok(());
        }
    }
    request()
}

/// Enqueue a service run without blocking build control on the cleanup pass.
fn request_cleanup() -> io::Result<()> {
    host_command::output(
        Command::new("systemctl").args([
            "--user",
            "start",
            "--no-block",
            "pg-disk-hygiene.service",
        ]),
        Duration::from_secs(3),
    )
    .map(drop)
}

/// Accept only a stable device identity across the free-space measurement.
fn sample(
    path: &Path,
    kind: Filesystem,
    free: &mut BTreeMap<u64, DiskSpace>,
    validate_mount: impl FnOnce(&Path) -> io::Result<()>,
    space: &dyn Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<()> {
    if matches!(kind, Filesystem::HandWriter) {
        automatic_reap::validate_hand_writer_root(path)?;
    }
    let device = fs::metadata(path)?.dev();
    if let Filesystem::Verified(expected) = kind {
        if device != expected {
            return Err(io::Error::other(
                "filesystem identity changed since inventory",
            ));
        }
    }
    if matches!(kind, Filesystem::Mountpoint) {
        validate_mount(path)?;
        let space = space(path)?.validate()?;
        require_device(path, device)?;
        free.entry(device).or_insert(space);
    } else if let std::collections::btree_map::Entry::Vacant(entry) = free.entry(device) {
        let space = space(path)?.validate()?;
        require_device(path, device)?;
        entry.insert(space);
    }
    Ok(())
}

/// Invalidate the sample if a mount moved while it was measured.
fn require_device(path: &Path, device: u64) -> io::Result<()> {
    if fs::metadata(path)?.dev() == device {
        Ok(())
    } else {
        Err(io::Error::other(
            "filesystem identity changed during measurement",
        ))
    }
}

#[cfg(test)]
#[path = "disk_pressure_tick_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "disk_pressure_tick_stopped_tests.rs"]
mod stopped_tests;
