//! Build drives from the receiving host's product profile and fleet registry.
use super::{
    resolve_configured, BuildMountProbe, DiskSpace, Placement, Sample, BUILD_MOUNTS, FREE_PERCENT,
};
use crate::host_profile::{expand_home, Drive, DriveRole, HostProfile, Selection};
use serde_json::Value;
use std::{
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

pub(super) struct BuildConfig {
    pub(super) host: Option<String>,
    pub(super) mounts: Option<OsString>,
    policy: Option<BuildPolicy>,
    managed_writer: bool,
}

pub(super) struct BuildPolicy {
    profile: HostProfile,
    home: String,
    state: PathBuf,
}

/// Read one local JSON configuration file, distinguishing a missing file from a bad one.
fn registry(path: &Path) -> io::Result<Option<Value>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl BuildConfig {
    /// Resolve the physical host from registry self. The incoming card cannot select its profile.
    pub(super) fn local() -> io::Result<Self> {
        let home = env::var("HOME").unwrap_or_default();
        let config = env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| (!home.is_empty()).then(|| Path::new(&home).join(".config")));
        let mut result = Self {
            host: env::var("PLANGRAPH_HOST_NAME").ok(),
            mounts: env::var_os(BUILD_MOUNTS).filter(|value| !value.is_empty()),
            policy: None,
            managed_writer: false,
        };
        #[cfg(all(target_os = "linux", debug_assertions, feature = "test-support"))]
        if result.mounts.is_none() {
            result.mounts = super::probe::test_build_mount().map(PathBuf::into_os_string);
        }
        let Some(config) = config else {
            return Ok(result);
        };
        let Some(registry) = registry(&config.join("plangraph/hosts.json"))? else {
            return Ok(result);
        };
        let Some(me) = registry["self"].as_str() else {
            return Ok(result);
        };
        let Some(entry) = registry["hosts"].as_array().and_then(|hosts| {
            hosts.iter().find(|host| {
                host["id"]
                    .as_str()
                    .is_some_and(|id| id.eq_ignore_ascii_case(me))
                    || host["aliases"].as_array().is_some_and(|aliases| {
                        aliases.iter().any(|alias| {
                            alias
                                .as_str()
                                .is_some_and(|alias| alias.eq_ignore_ascii_case(me))
                        })
                    })
            })
        }) else {
            return Ok(result);
        };
        let id = entry["id"]
            .as_str()
            .ok_or_else(|| io::Error::other("local fleet host id missing"))?;
        result.host = Some(id.to_owned());
        result.managed_writer = entry["roles"]
            .as_array()
            .is_some_and(|roles| roles.iter().any(|role| role == "implement"));
        if let Some(mounts) = entry["env"][BUILD_MOUNTS]
            .as_str()
            .filter(|value| !value.is_empty())
        {
            result.mounts = Some(expand_home(mounts, &home).into());
        }
        if let Some(checkout) = entry["repos"]["plangraph"]["root"].as_str() {
            if !id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
            {
                return Err(io::Error::other("invalid local fleet host id"));
            }
            let checkout = PathBuf::from(expand_home(checkout, &home));
            if !checkout.is_absolute() {
                return Err(io::Error::other("local product checkout must be absolute"));
            }
            let path = HostProfile::path_in(&checkout, id);
            if path.try_exists()? {
                let profile = HostProfile::load(&path)
                    .map_err(|error| io::Error::other(format!("disk_low: host {id}: {error}")))?;
                if profile.host != id {
                    return Err(io::Error::other(format!(
                        "disk_low: host {id}: host profile id differs"
                    )));
                }
                if let Some(mounts) = profile.env(&home, 0, &|_| None).remove(BUILD_MOUNTS) {
                    result.mounts = Some(mounts.into());
                    let state = env::var_os("XDG_STATE_HOME")
                        .filter(|path| !path.is_empty())
                        .map(PathBuf::from)
                        .unwrap_or_else(|| Path::new(&home).join(".local/state"))
                        .join("plangraph");
                    result.policy = Some(BuildPolicy {
                        profile,
                        home,
                        state,
                    });
                }
            }
        }
        Ok(result)
    }

    /// Resolve one placement with the configured drives and reject unmanaged cache fallback on workers.
    pub(super) fn resolve(&self, pin: Option<&Placement>, advance: bool) -> io::Result<Placement> {
        resolve_configured(
            self.mounts.as_deref(),
            env::var_os(FREE_PERCENT).as_deref(),
            pin,
            || {
                if self.managed_writer {
                    return Err(io::Error::other(format!(
                        "disk_low: host {}: missing build drives in host profile or {BUILD_MOUNTS}",
                        self.host.as_deref().unwrap_or("local")
                    )));
                }
                Ok(crate::cargo_cache::shared_cache_roots()?.remove(0))
            },
            &BuildMountProbe,
            self.policy.as_ref(),
            advance,
        )
    }

    /// A round-robin writer selects at admission even when readiness provided a tentative pin.
    pub(super) fn round_robin(&self) -> bool {
        self.policy
            .as_ref()
            .is_some_and(|policy| policy.profile.rule(DriveRole::Build) == Selection::RoundRobin)
    }
}

impl BuildPolicy {
    /// The default rule already uses the exact byte count in the shared mount selector.
    pub(super) fn selects_by_rule(&self) -> bool {
        self.profile.rule(DriveRole::Build) != Selection::MostFree
    }
    /// Match the same spelling that the host profile exports into its unit environment.
    fn path(&self, drive: &Drive) -> String {
        drive.expanded_path(&self.home)
    }

    /// Apply the per-drive floor at admission and on resume.
    pub(super) fn accepts(&self, mount: &Path, free: u64) -> bool {
        self.profile
            .drives_for(DriveRole::Build)
            .into_iter()
            .any(|drive| mount == Path::new(&self.path(drive)) && (free >> 30) >= drive.min_free_gb)
    }

    /// Select from verified eligible samples by the profile rule.
    pub(super) fn pick<'a>(
        &self,
        samples: &'a [Sample],
        advance: bool,
    ) -> io::Result<(&'a Path, DiskSpace)> {
        let find = |drive: &Drive| {
            let path = self.path(drive);
            samples
                .iter()
                .find(|sample| sample.eligible == Some(true) && sample.mount == Path::new(&path))
        };
        let role = DriveRole::Build;
        let cursor = match self.profile.rule(role) {
            Selection::RoundRobin if advance => self.profile.next_cursor(&self.state, role)?,
            Selection::RoundRobin => self.profile.cursor(&self.state, role)?,
            _ => 0,
        };
        let row = self
            .profile
            .pick(role, cursor, &|drive| Some(find(drive)?.free_bytes? >> 30))
            .and_then(find)
            .ok_or_else(|| {
                io::Error::other(format!(
                    "disk_low: host {}: no eligible build drive under profile rule",
                    self.profile.host
                ))
            })?;
        Ok((
            &row.mount,
            DiskSpace {
                free: row.free_bytes.unwrap(),
                total: row.total_bytes.unwrap(),
            },
        ))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::cargo_build_target::MountProbe;
    use std::{cell::Cell, ffi::OsStr};

    const GIB: u64 = 1 << 30;

    struct Drives {
        paths: [PathBuf; 2],
        free: Cell<[u64; 2]>,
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
                total: 100 * GIB,
            })
        }
    }

    fn fixture(home: &Path, first: &str, rule: &str) -> (BuildPolicy, Drives) {
        let paths = [home.to_owned(), home.with_extension("other")];
        fs::create_dir_all(&paths[1]).unwrap();
        let profile = HostProfile::parse(&format!(
            "host = 'fixture'\n[selection]\nbuild = '{rule}'\n[[drives]]\npath = '{first}'\nroles = ['build']\norder = 1\nmin_free_gb = 15\n[[drives]]\npath = '{}'\nroles = ['build']\norder = 2\nmin_free_gb = 1",
            paths[1].display(),
        )).unwrap();
        (
            BuildPolicy {
                profile,
                home: home.to_str().unwrap().into(),
                state: home.join(".local/state/plangraph"),
            },
            Drives {
                paths,
                free: Cell::new([20, 30]),
            },
        )
    }

    fn resolve_profile(
        policy: &BuildPolicy,
        drives: &Drives,
        advance: bool,
    ) -> io::Result<PathBuf> {
        let env = policy.profile.env(&policy.home, 0, &|_| None);
        let chosen = resolve_configured(
            env.get(BUILD_MOUNTS).map(OsStr::new),
            Some(OsStr::new("10")),
            None,
            || panic!("profile cannot fall back"),
            drives,
            Some(policy),
            advance,
        )?;
        Ok(chosen.mount.unwrap())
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
            assert!(!home
                .join(".local/state/plangraph/host-profile-cursor")
                .exists());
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
                for (advance, selected) in [(true, 0), (false, 1), (false, 1), (true, 1), (true, 0)]
                {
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
}

#[cfg(all(test, unix))]
#[test]
fn inventory_preserves_environment_mounts_with_malformed_registry() {
    const FIXTURE: &str = "PG_TEST_INVENTORY_MOUNT";
    if let Some(path) = env::var_os(FIXTURE).map(PathBuf::from) {
        assert!(super::inventory().1.iter().any(|entry| entry.mount == path));
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("plangraph");
    fs::create_dir(&config).unwrap();
    fs::write(config.join("hosts.json"), "{").unwrap();
    let offline = temp.path().join("offline");
    let output = std::process::Command::new(env::current_exe().unwrap())
        .args(["--exact", "cargo_build_target::profile::inventory_preserves_environment_mounts_with_malformed_registry"])
        .env("XDG_CONFIG_HOME", temp.path())
        .env(FIXTURE, &offline)
        .env(BUILD_MOUNTS, &offline)
        .output().unwrap();
    assert!(output.status.success(), "{output:?}");
}
