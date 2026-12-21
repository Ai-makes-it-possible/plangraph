//! Lightweight systemd tick, separate from the potentially long reclamation pass.
use pg_worker_core::{
    cargo_build_target, cleanup_policy, disk_pressure, disk_runtime, host_command, work_disks,
};
use std::{
    collections::BTreeMap,
    env, fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, UNIX_EPOCH},
};

/// Measure each configured work filesystem once and request the existing cleanup service.
pub(super) fn tick() -> io::Result<()> {
    let state = cleanup_policy::site_state()?;
    let roots = [PathBuf::from("/"), state.clone()];
    let env_roots = ["HOME", "PG_REPO", "PG_WORKTREES"]
        .into_iter()
        .filter_map(env::var_os)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let (builds, skipped) = cargo_build_target::inventory();
    let complete = skipped.is_empty();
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
    tick_with(
        &state,
        roots.into_iter().chain(env_roots),
        verified,
        work_disks::configured_mounts(),
        complete,
        disk_pressure::Limits::configured()?,
        request_cleanup,
    )
}

#[derive(Clone, Copy)]
enum Filesystem {
    Ordinary,
    Mountpoint,
    Verified(u64),
}

fn tick_with(
    state: &Path,
    roots: impl IntoIterator<Item = PathBuf>,
    verified: BTreeMap<PathBuf, u64>,
    work_mounts: Vec<PathBuf>,
    mut complete: bool,
    limits: disk_pressure::Limits,
    request: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let mut readings: BTreeMap<_, _> = roots
        .into_iter()
        .map(|path| (path, Filesystem::Ordinary))
        .collect();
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
    for (path, kind) in readings {
        if let Err(error) = sample(&path, kind, &mut free) {
            complete &=
                error.kind() == io::ErrorKind::NotFound && matches!(kind, Filesystem::Ordinary);
            eprintln!("disk pressure: {} unavailable: {error}", path.display());
        }
    }
    let at = UNIX_EPOCH.elapsed().map_err(io::Error::other)?.as_secs();
    let snapshot = disk_pressure::record_with(state, at, free, limits, complete, |snapshot| {
        snapshot.publish(state)
    })?;
    println!(
        "disk pressure at={at} cleanup_needed={}",
        snapshot.cleanup_needed()
    );
    if snapshot.cleanup_needed() {
        request()?;
    }
    Ok(())
}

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
fn sample(path: &Path, kind: Filesystem, free: &mut BTreeMap<u64, u64>) -> io::Result<()> {
    let device = fs::metadata(path)?.dev();
    if let Filesystem::Verified(expected) = kind {
        if device != expected {
            return Err(io::Error::other(
                "filesystem identity changed since inventory",
            ));
        }
    }
    if matches!(kind, Filesystem::Mountpoint) {
        let space = work_disks::mounted_space(path)?;
        require_device(path, device)?;
        free.entry(device).or_insert(space.free);
    } else if let std::collections::btree_map::Entry::Vacant(entry) = free.entry(device) {
        let space = disk_runtime::disk_space(path)?;
        require_device(path, device)?;
        entry.insert(space.free);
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
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn changed_build_mount_preserves_the_hold_and_requests_cleanup() {
        let fixture = tempfile::tempdir().unwrap();
        let mount = fixture.path().join("mount");
        fs::create_dir(&mount).unwrap();
        let actual = mount.metadata().unwrap().dev();
        let original = actual ^ 1;
        let limits = disk_pressure::Limits::new(1, 2, 3).unwrap();
        disk_pressure::record(fixture.path(), 1, BTreeMap::from([(original, 1)]), limits).unwrap();
        let starts = Cell::new(0);
        let tick = |device| {
            tick_with(
                fixture.path(),
                [mount.clone()],
                BTreeMap::from([(mount.clone(), device)]),
                vec![],
                true,
                limits,
                || {
                    starts.update(|n| n + 1);
                    Ok(())
                },
            )
            .unwrap();
        };
        tick(original);
        assert_eq!(starts.get(), 1);
        assert!(disk_pressure::require_capacity(fixture.path()).is_err());
        tick(actual);
        assert_eq!(starts.get(), 1);
        assert!(disk_pressure::require_capacity(fixture.path()).is_ok());
    }
}
