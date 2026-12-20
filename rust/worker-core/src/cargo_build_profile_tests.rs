//! Regression fixtures for native Cargo mount admission.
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
            mounts: generated.remove(BUILD_MOUNTS).map(Into::into),
            policy: generated.remove(BUILD_POLICY).map(Into::into),
            managed_writer: true,
        },
        Drives {
            paths,
            free: Cell::new([20, 30]),
            total: 100,
        },
    )
}

/// Native implement admission samples the configured build mount before pinning it.
#[test]
fn native_implement_admits_a_build_mount_with_136_gib_free() {
    let temp = tempfile::tempdir().unwrap();
    let mount = temp.path().canonicalize().unwrap().join("build");
    fs::create_dir(&mount).unwrap();
    let (config, mut drives) = fixture(&mount, mount.to_str().unwrap(), "pinned");
    drives.total = 256;
    drives.free.set([136, 30]);
    let admit = || {
        resolve_native_with(
            &config,
            None,
            false,
            "fixture",
            Some(OsStr::new("10")),
            &drives,
        )
    };
    let pin = admit().unwrap();
    assert_eq!(pin.mount.as_deref(), Some(mount.as_path()));
    assert_eq!(pin.primary, mount.join("plangraph/cargo-target"));
    assert_eq!(pin.free_bytes, Some(136 * GIB));
    drives.free.set([14, 30]);
    assert!(admit().unwrap_err().to_string().starts_with("disk_low:"));
}

fn resolve_profile(config: &BuildConfig, drives: &Drives, advance: bool) -> io::Result<PathBuf> {
    let chosen = config.resolve_with(None, !advance, Some(OsStr::new("10")), drives)?;
    Ok(chosen.mount.unwrap())
}

#[test]
fn fresh_native_pin_rechecks_current_headroom() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap().join("home");
    fs::create_dir(&home).unwrap();
    let (config, drives) = fixture(&home, home.to_str().unwrap(), "ordered");
    let percent = Some(OsStr::new("18"));
    let pin = config.resolve_with(None, true, percent, &drives).unwrap();
    let admit = |resume, floor| {
        resolve_native_with(
            &config,
            Some(&pin),
            resume,
            "fixture",
            Some(OsStr::new(floor)),
            &drives,
        )
    };
    for (free, floor) in [(14, "10"), (17, "18")] {
        drives.free.set([free, 30]);
        for resume in [false, true] {
            let error = admit(resume, floor).unwrap_err();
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
        assert!(output.status.success(), "{output:?}");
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
