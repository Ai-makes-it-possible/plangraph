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
                    result.policy = Some(BuildPolicy { profile, home });
                }
            }
        }
        Ok(result)
    }

    /// Resolve one placement with the configured drives and reject unmanaged cache fallback on workers.
    pub(super) fn resolve(&self, pin: Option<&Placement>) -> io::Result<Placement> {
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
        )
    }
}

impl BuildPolicy {
    /// The default rule already uses the exact byte count in the shared mount selector.
    pub(super) fn selects_by_rule(&self) -> bool {
        self.profile.rule(DriveRole::Build) != Selection::MostFree
    }
    /// Match the same spelling that the host profile exports into its unit environment.
    fn path(&self, drive: &Drive) -> String {
        expand_home(drive.path.trim_end_matches('/'), &self.home)
    }

    /// Apply the per-drive floor at admission and on resume.
    pub(super) fn accepts(&self, mount: &Path, free: u64) -> bool {
        self.profile
            .drives_for(DriveRole::Build)
            .into_iter()
            .any(|drive| mount == Path::new(&self.path(drive)) && (free >> 30) >= drive.min_free_gb)
    }

    /// Select from verified eligible samples by the profile rule.
    pub(super) fn pick<'a>(&self, samples: &'a [Sample]) -> io::Result<(&'a Path, DiskSpace)> {
        let find = |drive: &Drive| {
            let path = self.path(drive);
            samples
                .iter()
                .find(|sample| sample.eligible == Some(true) && sample.mount == Path::new(&path))
        };
        let role = DriveRole::Build;
        let cursor = if self.profile.rule(role) == Selection::RoundRobin {
            let state = env::var_os("XDG_STATE_HOME")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| Path::new(&self.home).join(".local/state"))
                .join("plangraph");
            self.profile.next_cursor(&state, role)?
        } else {
            0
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
