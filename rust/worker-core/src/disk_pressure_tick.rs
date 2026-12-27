//! Lightweight systemd tick, separate from the potentially long reclamation pass.
use crate::{
    automatic_reap, cargo_build_target, cleanup_policy, disk_hygiene_drive, disk_pressure,
    disk_runtime, host_command, work_disks,
};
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
    let outer = outer_pressure();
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
        || {
            requested.set(true);
            request_cleanup()
        },
        |roots| {
            let enabled = env::var_os("PG_DISK_PAUSE_BUILDS").is_some_and(|value| value == "1");
            disk_pressure::control_builds(state, &roots, enabled)
        },
    );
    let outer_request = if !requested.get() && !matches!(outer, Ok(false)) {
        request_cleanup()
    } else {
        Ok(())
    };
    if let Some(error) = settings_error {
        if let Err(tick_error) = result {
            eprintln!("disk pressure: {tick_error}");
        }
        return Err(error);
    }
    result.and(outer.map(drop)).and(outer_request)
}

/// Request the report-producing hygiene pass on outer pressure or an unreadable configured drive.
fn outer_pressure() -> io::Result<bool> {
    let mut needed = false;
    let mut failure = None;
    let end = Instant::now() + Duration::from_secs(10);
    for drive in disk_hygiene_drive::configured()? {
        match drive.needs_pass(end) {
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

    /// Even with healthy inner devices, each outer limit or a missing outer reading starts hygiene.
    #[test]
    fn outer_pressure_requests_cleanup_from_tick() {
        const CASE: &str = "PG_TEST_OUTER_PRESSURE_TICK";
        if let Some(case) = env::var_os(CASE) {
            let state = crate::cleanup_policy::site_state().unwrap();
            let mount = state.parent().unwrap().join("drive");
            if case == "missing" {
                fs::remove_dir(&mount).unwrap();
            }
            let result = crate::reap_journal::with_inventory(Some(vec![mount]), || {
                tick_with_limits(&state, disk_pressure::Limits::new(1, 2, 3).unwrap())
            });
            if case == "missing" {
                assert!(result
                    .unwrap_err()
                    .to_string()
                    .contains("outer free space unavailable"));
            } else {
                result.unwrap();
            }
            assert!(disk_pressure::require_capacity(&state).is_ok());
            return;
        }

        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let mount = home.join("drive");
        fs::create_dir(&mount).unwrap();
        let high = (disk_runtime::disk_space(&mount).unwrap().total >> 30) + 1;
        let config = home.join(".config/plangraph");
        let profiles = home.join("configuration/hosts");
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(&profiles).unwrap();
        fs::write(
            config.join("hosts.json"),
            serde_json::json!({"self":"fixture","hosts":[{"id":"fixture","repos":{"plangraph":{"root":home}}}]}).to_string(),
        )
        .unwrap();
        crate::executable_test_support::write_script(
            &home,
            "systemctl",
            "#!/bin/sh\n[ \"$*\" = '--user start --no-block pg-disk-hygiene.service' ] || exit 1\nprintf 'cleanup\\n' >> \"$PLANGRAPH_SPAWN_STATE/requests\"\n",
        );
        for (case, setting) in [
            ("healthy", "cleanup_free_gb = 0".to_owned()),
            ("alarm", format!("alarm_free_gb = {high}")),
            ("cleanup", format!("cleanup_free_gb = {high}")),
            ("missing", "cleanup_free_gb = 0".to_owned()),
        ] {
            let state = home.join(case);
            fs::write(
                profiles.join("fixture.toml"),
                format!("host = \"fixture\"\n[[drives]]\npath = {:?}\nroles = [\"cache\"]\norder = 1\n{setting}\n", mount.to_str().unwrap()),
            )
            .unwrap();
            let requests = state.join("requests");
            let output = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "disk_pressure_tick::tests::outer_pressure_requests_cleanup_from_tick",
                    "--nocapture",
                ])
                .env_clear()
                .env(CASE, case)
                .env("HOME", &home)
                .env("XDG_CONFIG_HOME", home.join(".config"))
                .env("PATH", &home)
                .env("PLANGRAPH_SPAWN_STATE", state)
                .output()
                .unwrap();
            assert!(output.status.success(), "{case}: {output:?}");
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(stdout.contains("test result: ok. 1 passed"), "{stdout}");
            assert!(stdout.contains("cleanup_needed=false"), "{case}: {stdout}");
            if case == "healthy" {
                assert!(!requests.exists());
            } else {
                assert_eq!(fs::read_to_string(requests).unwrap(), "cleanup\n", "{case}");
            }
        }
    }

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
#[path = "disk_pressure_tick_stopped_tests.rs"]
mod stopped_tests;
