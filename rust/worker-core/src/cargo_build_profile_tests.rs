//! Placement probes and profile-loading fixtures.
use super::*;
use crate::disk_runtime::DiskSpace;
use std::cell::Cell;

const GIB: u64 = 1 << 30;

struct Drives {
    paths: [PathBuf; 2],
    free: Cell<[u64; 2]>,
    total: u64,
}

impl MountProbe for Drives {
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        Ok(self.paths.to_vec())
    }

    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        Ok((u64::from(self.paths.iter().any(|mount| mount == path)), 7))
    }

    fn writable(&self, _: &Path, _: bool) -> bool {
        true
    }

    fn sample(&self, path: &Path) -> io::Result<DiskSpace> {
        Ok(DiskSpace {
            free: self.free.get()[usize::from(path == self.paths[1])] * GIB,
            total: self.total * GIB,
        })
    }
}

fn fixture(home: &Path, first: &str, rule: &str) -> (BuildConfig, Drives) {
    let paths = [home.to_owned(), home.with_extension("other")];
    fs::create_dir_all(&paths[1]).unwrap();
    let profile = HostProfile::parse(&format!(
        "host = 'fixture'\n[selection]\nbuild = '{rule}'\n[[drives]]\npath = '{first}'\nroles = ['build']\norder = 1\nmin_free_gb = 15\n[[drives]]\npath = '{}'\nroles = ['build']\norder = 2\nmin_free_gb = 1",
        paths[1].display(),
    )).unwrap();
    let mut generated = profile.env(home.to_str().unwrap(), 0, &|_| None);
    (
        BuildConfig {
            host: Some(profile.host),
            #[cfg(target_os = "linux")]
            drives: profile.drives,
            mounts: generated.remove(BUILD_MOUNTS).map(Into::into),
            policy: generated.remove(BUILD_POLICY).map(Into::into),
            managed_writer: true,
            selection: None,
            state: crate::cleanup_policy::site_state().ok(),
        },
        Drives {
            paths,
            free: Cell::new([20, 30]),
            total: 100,
        },
    )
}

/// A saved writer can resume on the large unprofiled mount that admitted its start.
#[test]
fn a_large_build_mount_keeps_a_saved_writer_with_the_writer_floor() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap().join("home");
    fs::create_dir(&home).unwrap();
    let (mut config, mut drives) = fixture(&home, home.to_str().unwrap(), "ordered");
    config.policy = None;
    drives.total = 2000;
    drives.free.set([100, 100]);
    let lookup = |key: &str| match key {
        BUILD_MOUNTS => config.mounts.clone(),
        _ => None,
    };
    let pin = start_build(&lookup, None, "fixture", true, &drives)
        .unwrap()
        .unwrap();
    assert_eq!(pin.mount.as_deref(), Some(home.as_path()));
    let resume = |percent| {
        resolve_native_with(
            &config,
            Some(&pin),
            Admission {
                resume: true,
                ..Admission::default()
            },
            "fixture",
            percent,
            &drives,
        )
    };
    assert_eq!(resume(None).unwrap(), pin);
    assert_eq!(
        resume(Some(OsStr::new("10"))).unwrap_err().kind(),
        io::ErrorKind::StorageFull
    );
    assert_eq!(
        config
            .resolve_with(None, Admission::default(), None, &drives)
            .unwrap_err()
            .kind(),
        io::ErrorKind::StorageFull,
    );
}

/// The startup probe resolves a round-robin host and takes no turn of the cursor.
#[test]
fn the_startup_probe_resolves_a_round_robin_host_without_taking_a_turn() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap().join("home");
    fs::create_dir(&home).unwrap();
    let (mut config, drives) = fixture(&home, home.to_str().unwrap(), "round-robin");
    let state = temp.path().join("state");
    config.state = Some(state.clone());
    let placement = resolve_unheld_with(config, None, &drives).unwrap();
    assert!(placement.mount.is_some(), "{placement:?}");
    assert!(!state.join("drive-selection").exists());
}

/// The startup writability probe finds a target while every build drive is held; a build does not.
#[test]
fn the_startup_probe_resolves_a_target_while_every_build_drive_is_held() {
    use crate::disk_pressure::{record, Limits};
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap().join("home");
    fs::create_dir(&home).unwrap();
    let (mut config, drives) = fixture(&home, home.to_str().unwrap(), "ordered");
    let state = temp.path().join("state");
    config.state = Some(state.clone());
    let limits = Limits::new(5 * GIB, 10 * GIB, 15 * GIB).unwrap();
    record(&state, 100, [(1, 4 * GIB)].into(), limits).unwrap();
    let refused = config
        .resolve_with(None, Admission::default(), None, &drives)
        .unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::StorageFull, "{refused}");
    assert!(resolve_unheld_with(config, None, &drives).is_ok());
}

fn resolve_profile(config: &BuildConfig, drives: &Drives, advance: bool) -> io::Result<PathBuf> {
    let admission = Admission {
        preview: !advance,
        ..Admission::default()
    };
    let chosen = config.resolve_with(None, admission, Some(OsStr::new("10")), drives)?;
    Ok(chosen.mount.unwrap())
}

#[test]
fn fresh_native_pin_rechecks_current_headroom() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap().join("home");
    fs::create_dir(&home).unwrap();
    let (config, drives) = fixture(&home, home.to_str().unwrap(), "ordered");
    let percent = Some(OsStr::new("18"));
    let question = Admission {
        preview: true,
        ..Admission::default()
    };
    let pin = config
        .resolve_with(None, question, percent, &drives)
        .unwrap();
    let admit = |resume, floor| {
        let admission = Admission {
            resume,
            ..Admission::default()
        };
        resolve_native_with(
            &config,
            Some(&pin),
            admission,
            "fixture",
            Some(OsStr::new(floor)),
            &drives,
        )
    };
    for (free, floor) in [(14, "10"), (17, "18")] {
        drives.free.set([free, 30]);
        for resume in [false, true] {
            let error = admit(resume, floor).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::StorageFull);
            assert!(
                error
                    .to_string()
                    .contains("pinned build mount below configured floor"),
                "{error}"
            );
        }
    }
    drives.free.set([19, 30]);
    assert_eq!(admit(false, "18").unwrap(), pin);
}

#[test]
fn home_root_drive_paths_expand_before_trimming() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap().join("home");
    fs::create_dir(&home).unwrap();
    for alias in ["~/", "$HOME/"] {
        let (policy, drives) = fixture(&home, alias, "ordered");
        assert_eq!(resolve_profile(&policy, &drives, false).unwrap(), home);
    }
}

#[test]
fn profile_probes_preserve_round_robin_and_resolve_all_rules() {
    const FIXTURE: &str = "PG_TEST_ROUND_ROBIN_STATE";
    if env::var_os(FIXTURE).is_none() {
        let state = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "cargo_build_target::profile::tests::profile_probes_preserve_round_robin_and_resolve_all_rules"])
            .env(FIXTURE, state.path())
            .env("PLANGRAPH_SPAWN_STATE", state.path())
            .output().unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
            "{output:?}"
        );
        return;
    }
    let cursor = PathBuf::from(env::var_os(FIXTURE).unwrap()).join("drive-selection/build.cursor");
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap().join("home");
    fs::create_dir(&home).unwrap();
    for (rule, expected) in [
        ("most-free", 1),
        ("ordered", 0),
        ("pinned", 0),
        ("round-robin", 0),
    ] {
        let (policy, drives) = fixture(&home, home.to_str().unwrap(), rule);
        assert_eq!(
            resolve_profile(&policy, &drives, false).unwrap(),
            drives.paths[expected]
        );
        assert_eq!(
            resolve_profile(&policy, &drives, false).unwrap(),
            drives.paths[expected]
        );
        assert!(!cursor.exists());
        drives.free.set([14, 30]);
        if rule == "pinned" {
            assert!(resolve_profile(&policy, &drives, false).is_err());
        } else {
            assert_eq!(
                resolve_profile(&policy, &drives, false).unwrap(),
                drives.paths[1]
            );
        }
        drives.free.set([20, 9]);
        assert_eq!(
            resolve_profile(&policy, &drives, false).unwrap(),
            drives.paths[0]
        );
        if rule == "round-robin" {
            drives.free.set([20, 30]);
            for (advance, selected) in [(true, 0), (false, 1), (false, 1), (true, 1), (true, 0)] {
                assert_eq!(
                    resolve_profile(&policy, &drives, advance).unwrap(),
                    drives.paths[selected]
                );
            }
            drives.free.set([20, 9]);
            assert_eq!(
                resolve_profile(&policy, &drives, true).unwrap(),
                drives.paths[0]
            );
        }
    }
}

#[test]
fn inventory_preserves_environment_mounts_with_malformed_registry() {
    const FIXTURE: &str = "PG_TEST_INVENTORY_MOUNT";
    if let Some(path) = env::var_os(FIXTURE).map(PathBuf::from) {
        assert!(super::super::inventory()
            .1
            .iter()
            .any(|entry| entry.mount == path));
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("plangraph");
    fs::create_dir(&config).unwrap();
    fs::write(config.join("hosts.json"), "{").unwrap();
    let offline = temp.path().join("offline");
    let output = std::process::Command::new(env::current_exe().unwrap())
        .args(["--exact", "cargo_build_target::profile::tests::inventory_preserves_environment_mounts_with_malformed_registry"])
        .env("XDG_CONFIG_HOME", temp.path())
        .env(FIXTURE, &offline)
        .env(BUILD_MOUNTS, &offline)
        .output().unwrap();
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
        "{output:?}"
    );
}
