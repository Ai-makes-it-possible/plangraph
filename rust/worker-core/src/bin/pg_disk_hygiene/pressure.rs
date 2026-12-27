//! Lightweight systemd tick, separate from the potentially long reclamation pass.
use pg_worker_core::{
    automatic_reap, cargo_build_target, cleanup_policy, disk_pressure, disk_runtime, host_command,
    work_disks,
};
use std::{
    collections::BTreeMap,
    env, fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, UNIX_EPOCH},
};

/// Measure known work filesystems and request cleanup only with readable writer settings.
pub(super) fn tick() -> io::Result<()> {
    let state = cleanup_policy::site_state()?;
    let limits = disk_pressure::Limits::configured()?;
    let roots = [PathBuf::from("/"), state.clone()];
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
    let (writer_roots, settings_error) = match automatic_reap::hand_writer_roots() {
        Ok(roots) => (roots, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let result = tick_with(
        &state,
        roots.into_iter().chain(env_roots),
        verified,
        work_mounts,
        writer_roots,
        complete && settings_error.is_none(),
        limits,
        || {
            if settings_error.is_none() {
                request_cleanup()?;
            }
            Ok(())
        },
        |roots| {
            let enabled = env::var_os("PG_DISK_PAUSE_BUILDS").is_some_and(|value| value == "1");
            disk_pressure::control_builds(&state, &roots, enabled)
        },
    );
    if let Some(error) = settings_error {
        if let Err(tick_error) = result {
            eprintln!("disk pressure: {tick_error}");
        }
        return Err(error);
    }
    result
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
        if matches!(kind, Filesystem::HandWriter)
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
        match sample(&path, kind, &mut free, disk_pressure::validate_work_mount) {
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
    let at = UNIX_EPOCH.elapsed().map_err(io::Error::other)?.as_secs();
    let snapshot = disk_pressure::record_tick(state, at, free, limits, complete)?;
    println!(
        "disk pressure at={at} cleanup_needed={}",
        snapshot.cleanup_needed()
    );
    let cleanup = snapshot.cleanup_needed().then(request).transpose();
    let builds = control(pause_roots);
    cleanup.and(builds)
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
fn sample(
    path: &Path,
    kind: Filesystem,
    free: &mut BTreeMap<u64, u64>,
    validate_mount: impl FnOnce(&Path) -> io::Result<()>,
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
        let space = disk_runtime::disk_space(path)?.validate()?;
        require_device(path, device)?;
        free.entry(device).or_insert(space.free);
    } else if let std::collections::btree_map::Entry::Vacant(entry) = free.entry(device) {
        let space = disk_runtime::disk_space(path)?.validate()?;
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

    /// A mounted filesystem can be sampled without creating a worktree container on it.
    #[test]
    fn samples_a_mount_without_a_worktree_container() {
        let fixture = tempfile::tempdir().unwrap();
        let mount = fixture.path().canonicalize().unwrap();
        assert!(!work_disks::worktree_root(&mount).exists());
        let mut free = BTreeMap::new();
        let validated = Cell::new(false);
        sample(&mount, Filesystem::Mountpoint, &mut free, |path| {
            assert_eq!(path, mount);
            validated.set(true);
            Ok(())
        })
        .unwrap();
        assert!(validated.get());
        assert!(free.contains_key(&mount.metadata().unwrap().dev()));
    }

    #[test]
    fn mountpoint_sample_rejects_a_symlink() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let mount = root.join("mount");
        let alias = root.join("alias");
        fs::create_dir(&mount).unwrap();
        std::os::unix::fs::symlink(&mount, &alias).unwrap();

        let mut free = BTreeMap::new();
        let error = sample(
            &alias,
            Filesystem::Mountpoint,
            &mut free,
            disk_pressure::validate_work_mount,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "invalid work mount");
        assert!(free.is_empty());
    }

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
                vec![],
                true,
                limits,
                || {
                    starts.update(|n| n + 1);
                    Ok(())
                },
                |_| Ok(()),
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

#[cfg(test)]
mod stopped_tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    /// One stopped Cargo process produces a single logical alarm and clears the latch on resume.
    #[test]
    fn hand_writer_pressure_records_stopped_builds() {
        let fixture = tempfile::tempdir().unwrap();
        let cargo = fixture.path().join("cargo");
        pg_worker_core::executable_test_support::write_executable(
            &cargo,
            fs::read("/bin/sh").unwrap(),
        );
        let mut child = Command::new(cargo)
            .args(["-c", "kill -STOP $$"])
            .spawn()
            .unwrap();
        let pid = child.id();
        let mut status = 0;
        // SAFETY: waitpid receives our child's PID and a valid status pointer.
        assert_eq!(
            unsafe { libc::waitpid(pid as i32, &mut status, libc::WUNTRACED) },
            pid as i32
        );
        assert_eq!(
            std::process::ExitStatus::from_raw(status).stopped_signal(),
            Some(libc::SIGSTOP)
        );
        let tick = || {
            tick_with(
                fixture.path(),
                [fixture.path().to_path_buf()],
                BTreeMap::new(),
                vec![],
                vec![],
                true,
                disk_pressure::Limits::new(1, 2, 3).unwrap(),
                || Ok(()),
                |_| Ok(()),
            )
            .unwrap();
        };
        let ledger = fixture.path().join("disk-build-pressure.json");
        let snapshot =
            || serde_json::from_slice::<serde_json::Value>(&fs::read(&ledger).unwrap()).unwrap();
        let outbox = fixture.path().join("watchdog/outbox");
        let alarms = || {
            fs::read_dir(&outbox)
                .into_iter()
                .flatten()
                .map(|row| {
                    serde_json::from_slice::<serde_json::Value>(
                        &fs::read(row.unwrap().path()).unwrap(),
                    )
                    .unwrap()
                })
                .collect::<Vec<_>>()
        };
        let during_stop = std::panic::catch_unwind(|| {
            tick();
            assert!(alarms().is_empty());
            let save_old_start = |gap: u64| {
                let mut row = snapshot();
                let last = &mut row["stopped_builds"]["last_at"];
                *last = (last.as_u64().unwrap() - gap).into();
                let since = row["stopped_builds"]["since"].as_object_mut().unwrap();
                let start = since
                    .iter_mut()
                    .find(|(id, _)| id.starts_with(&format!("{pid}/")))
                    .unwrap()
                    .1;
                *start = (start.as_u64().unwrap() - 11 * 60).into();
                fs::write(&ledger, serde_json::to_vec(&row).unwrap()).unwrap();
            };
            save_old_start(120);
            tick();
            assert!(alarms().is_empty());
            save_old_start(60);
            tick();
            save_old_start(120);
            tick();
            tick();
            let queued = alarms();
            assert_eq!(queued.len(), 2, "one alert per recipient: {queued:?}");
            assert!(queued
                .iter()
                .all(|row| row["message"] == "builds stopped for more than 10 minutes"));
            assert_eq!(snapshot()["stopped_builds"]["alerted"], true);
        });
        // SAFETY: the stopped child remains ours until wait.
        assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGCONT) }, 0);
        child.wait().unwrap();
        if let Err(error) = during_stop {
            std::panic::resume_unwind(error);
        }
        tick();
        tick();
        assert_eq!(snapshot()["stopped_builds"]["alerted"], false);
        assert_eq!(alarms().len(), 2);
    }
}
