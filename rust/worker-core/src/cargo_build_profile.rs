//! Build drives from the receiving host's product profile and fleet registry.
use super::{
    configured_mounts, resolve_with_policy, BuildMountProbe, MountProbe, Placement, BUILD_MOUNTS,
    BUILD_SELECTION, FREE_PERCENT,
};
use crate::host_profile::{drive_policy::DrivePolicy, expand_home, HostProfile, BUILD_POLICY};
use serde_json::Value;
use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
};

pub const HOST_REGISTRY: &str = "PLANGRAPH_BUILD_HOST_REGISTRY";

pub(super) struct BuildConfig {
    host: Option<String>,
    pub(super) mounts: Option<OsString>,
    policy: Option<OsString>,
    managed_writer: bool,
}

/// Admit a build or revalidate headroom on a saved run's mount.
pub fn resolve(pin: Option<&Placement>) -> io::Result<Placement> {
    BuildConfig::local()?.resolve(pin, false)
}

/// Read the build placement without advancing the round-robin cursor.
pub fn preview() -> io::Result<Placement> {
    BuildConfig::local()?.resolve(None, true)
}

/// Select the primary drive for the local host in an explicit registry.
pub fn preview_registry(path: &Path, home: &Path) -> io::Result<Placement> {
    let home = home
        .to_str()
        .ok_or_else(|| io::Error::other("host home is not UTF-8"))?;
    let config = BuildConfig {
        host: None,
        mounts: None,
        policy: None,
        managed_writer: false,
    };
    config
        .with_registry(path, home, &HostProfile::config_directory(Path::new(home)))?
        .resolve(None, true)
}

/// Admit on the receiving host, moving legacy pins onto configured build drives.
pub fn resolve_native(pin: Option<&Placement>, resume: bool, host: &str) -> io::Result<Placement> {
    let config = BuildConfig::local()?;
    resolve_native_with(
        &config,
        pin,
        resume,
        host,
        env::var_os(FREE_PERCENT).as_deref(),
        &BuildMountProbe,
    )
}

/// Apply native admission to the receiving host's mount readings.
fn resolve_native_with(
    config: &BuildConfig,
    pin: Option<&Placement>,
    resume: bool,
    host: &str,
    percent: Option<&OsStr>,
    probe: &impl MountProbe,
) -> io::Result<Placement> {
    if let Some(pin) = pin.filter(|pin| pin.mount.is_none()) {
        pin.validate_with(probe)?;
    }
    let retained = if let Some((pin, mount)) = pin.and_then(|pin| Some((pin, pin.mount.as_ref()?)))
    {
        if !configured_mounts(config.mounts.as_deref()).is_some_and(|mounts| mounts.contains(mount))
        {
            return Err(io::Error::other(format!(
                "disk_low: host {}: pinned Cargo mount is absent from {BUILD_MOUNTS}",
                config.host.as_deref().unwrap_or(host)
            )));
        }
        if !resume
            && config
                .policy(false)?
                .is_some_and(|policy| policy.round_robin())
        {
            // A round-robin preview only suggests a mount. Admit from current readings.
            pin.validate_with(probe)?;
            None
        } else {
            Some(pin)
        }
    } else {
        None
    };
    if config.mounts.is_none() {
        return Err(config.missing_mounts(host));
    }
    config.resolve_with(retained, false, percent, probe)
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
        let mounts = env::var_os(BUILD_MOUNTS).filter(|value| !value.is_empty());
        #[cfg(all(target_os = "linux", debug_assertions, feature = "test-support"))]
        let mounts =
            mounts.or_else(|| super::probe::test_build_mount().map(PathBuf::into_os_string));
        let result = Self {
            host: env::var("PLANGRAPH_HOST_NAME").ok(),
            mounts,
            policy: env::var_os(BUILD_POLICY).filter(|value| !value.is_empty()),
            managed_writer: false,
        };
        let Some(config) = config.map(|root| root.join("plangraph")) else {
            return Ok(result);
        };
        let path = env::var_os(HOST_REGISTRY)
            .filter(|path| !path.is_empty())
            .map_or_else(|| config.join("hosts.json"), PathBuf::from);
        result.with_registry(&path, &home, &config)
    }

    /// Bind build drive settings to the receiving host named by this registry.
    fn with_registry(mut self, path: &Path, home: &str, config: &Path) -> io::Result<Self> {
        let Some(registry) = registry(path)? else {
            return Ok(self);
        };
        let Some(me) = registry["self"].as_str() else {
            return Ok(self);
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
            return Ok(self);
        };
        let id = entry["id"]
            .as_str()
            .ok_or_else(|| io::Error::other("local fleet host id missing"))?;
        self.host = Some(id.to_owned());
        self.managed_writer = entry["roles"]
            .as_array()
            .is_some_and(|roles| roles.iter().any(|role| role == "implement"));
        if let Some(mounts) = entry["env"][BUILD_MOUNTS]
            .as_str()
            .filter(|value| !value.is_empty())
        {
            let paths =
                env::split_paths(mounts).map(|path| expand_home(&path.to_string_lossy(), home));
            let mounts = env::join_paths(paths).map_err(io::Error::other)?;
            if self.mounts.as_ref() != Some(&mounts) {
                self.policy = None;
            }
            self.mounts = Some(mounts);
            if let Some(policy) = entry["env"][BUILD_POLICY].as_str() {
                self.policy = Some(policy.into());
            }
        }
        if let Some(checkout) = entry["repos"]["plangraph"]["root"].as_str() {
            if !id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
            {
                return Err(io::Error::other("invalid local fleet host id"));
            }
            let checkout = PathBuf::from(expand_home(checkout, home));
            if !checkout.is_absolute() {
                return Err(io::Error::other("local product checkout must be absolute"));
            }
            if let Some(profile) = HostProfile::for_site(config, &checkout, id)
                .map_err(|error| io::Error::other(format!("disk_low: host {id}: {error}")))?
            {
                let mut generated = profile.env(home, 0, &|_| None);
                if let Some(mounts) = generated.remove(BUILD_MOUNTS) {
                    self.mounts = Some(mounts.into());
                    self.policy = generated.remove(BUILD_POLICY).map(Into::into);
                }
            }
        }
        Ok(self)
    }

    /// Use the shared policy for profile and legacy mounts, with preview limited to reads.
    fn resolve(&self, pin: Option<&Placement>, preview: bool) -> io::Result<Placement> {
        self.resolve_with(
            pin,
            preview,
            env::var_os(FREE_PERCENT).as_deref(),
            &BuildMountProbe,
        )
    }

    /// Resolve placement using the supplied free-space floor and mount probe.
    fn resolve_with(
        &self,
        pin: Option<&Placement>,
        preview: bool,
        percent: Option<&OsStr>,
        probe: &impl MountProbe,
    ) -> io::Result<Placement> {
        resolve_with_policy(
            self.mounts.as_deref(),
            percent,
            self.policy(preview)?,
            pin,
            crate::work_disks::ordered_rule(BUILD_SELECTION),
            || {
                if self.managed_writer {
                    return Err(self.missing_mounts("local"));
                }
                Ok(crate::cargo_cache::shared_cache_roots()?.remove(0))
            },
            probe,
        )
    }

    /// Parse the drive rule and mount floors emitted together by the profile.
    fn policy(&self, preview: bool) -> io::Result<Option<DrivePolicy>> {
        self.policy
            .as_deref()
            .map(|value| {
                let count =
                    configured_mounts(self.mounts.as_deref()).map_or(0, |mounts| mounts.len());
                let policy = DrivePolicy::parse(value, count)?;
                Ok(if preview { policy.preview() } else { policy })
            })
            .transpose()
    }

    /// Identify the receiving host when required build drives are absent.
    fn missing_mounts(&self, fallback: &str) -> io::Error {
        io::Error::other(format!(
            "disk_low: host {}: missing build drives in host profile or {BUILD_MOUNTS}",
            self.host.as_deref().unwrap_or(fallback)
        ))
    }
}

#[cfg(all(test, unix))]
#[path = "cargo_build_profile_tests.rs"]
mod tests;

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
