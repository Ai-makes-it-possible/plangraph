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
            None,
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

/// Every disk is measured against its own total without extending a build hold.
#[test]
fn cleanup_percentage_triggers_without_a_build_hold() {
    let fixture = tempfile::tempdir().unwrap();
    let gib = 1 << 30;
    let limits = disk_pressure::Limits::new(5 * gib, 10 * gib, 15 * gib).unwrap();
    let percent = cleanup_percent(None).unwrap();
    let space = |free, total| DiskSpace {
        free: free * gib,
        total: total * gib,
    };
    for (checkout, writer, needed) in [(16, 120, true), (12, 160, true), (16, 160, false)] {
        let spaces = BTreeMap::from([(1, space(checkout, 100)), (2, space(writer, 1_000))]);
        assert_eq!(
            reconcile(fixture.path(), spaces, limits, true, Some(percent)).unwrap(),
            needed
        );
        assert!(disk_pressure::require_capacity(fixture.path()).is_ok());
    }
    assert_eq!(cleanup_percent(Some("20".as_ref())).unwrap(), 20);
    assert!(cleanup_percent(Some("101".as_ref())).is_err());
}
