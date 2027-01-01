//! Build drives from the receiving host's product profile and fleet registry.
use super::{
    configured_mounts, pin_room, resolve_with_policy, BuildMountProbe, BuildRules, Checkout,
    MountProbe, Placement, BUILD_MOUNTS, BUILD_SELECTION, FREE_PERCENT,
};
use crate::host_profile::{
    drive_policy::{free_share, Choice, DrivePolicy},
    expand_home, HostProfile, Selection, BUILD_POLICY,
};
use serde_json::Value;
use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
#[path = "cargo_manual_target.rs"]
mod manual;
#[cfg(target_os = "linux")]
pub(crate) use manual::hand_writer_target;

pub(super) struct BuildConfig {
    host: Option<String>,
    #[cfg(target_os = "linux")]
    pub(super) drives: Vec<crate::host_profile::Drive>,
    pub(super) mounts: Option<OsString>,
    policy: Option<OsString>,
    managed_writer: bool,
    selection: Option<OsString>,
    state: Option<PathBuf>,
}

/// The kind of build admission.
#[derive(Clone, Copy, Default)]
struct Admission {
    /// The saved run of a writer comes back to its drive.
    resume: bool,
    /// Use the writer's default build floor for a start, resume, or publication.
    writer_floor: bool,
    /// A question, which takes no round-robin turn.
    preview: bool,
    /// No drive is passed over for being held: the question is where a target is.
    unheld: bool,
}

/// Check whether Cargo build mounts are configured, without probing the filesystems.
pub fn has_configured_mounts(lookup: &dyn Fn(&str) -> Option<OsString>) -> io::Result<bool> {
    Ok(BuildConfig::local_with(lookup)?
        .mounts
        .is_some_and(|mounts| !mounts.is_empty()))
}

/// Admit a build that runs in `checkout`, or revalidate headroom on a saved run's mount.
pub fn resolve(pin: Option<&Placement>, checkout: Checkout<'_>) -> io::Result<Placement> {
    crate::disk_pressure::admit_beforehand(&|key| env::var_os(key), checkout)?;
    let placement = resolve_local(pin, false)?;
    crate::disk_pressure::admit_placement(&placement, checkout)?;
    Ok(placement)
}

/// Admit the Cargo build that prepares a writer's publication policy.
#[cfg(target_os = "linux")]
pub(crate) fn resolve_writer(checkout: &Path) -> io::Result<Placement> {
    resolve_writer_with(&|key| env::var_os(key), Checkout::At(checkout), || {
        Ok(crate::cargo_cache::shared_cache_roots()?.remove(0))
    })
}

/// Apply writer admission to build settings supplied by the receiving host.
#[cfg(target_os = "linux")]
fn resolve_writer_with(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    checkout: Checkout<'_>,
    legacy: impl FnOnce() -> io::Result<PathBuf>,
) -> io::Result<Placement> {
    crate::disk_pressure::admit_beforehand(lookup, checkout)?;
    let placement = BuildConfig::local_with(lookup)?.resolve_with_cache(
        None,
        Admission {
            writer_floor: true,
            ..Admission::default()
        },
        lookup(FREE_PERCENT).as_deref(),
        &BuildMountProbe,
        legacy,
    )?;
    crate::disk_pressure::admit_placement_with(lookup, &placement, checkout)?;
    Ok(placement)
}

/// Read the build placement of a build that runs in `checkout` without advancing the
/// round-robin cursor.
pub fn preview(checkout: Checkout<'_>) -> io::Result<Placement> {
    crate::disk_pressure::admit_beforehand(&|key| env::var_os(key), checkout)?;
    let placement = resolve_local(None, true)?;
    crate::disk_pressure::admit_placement(&placement, checkout)?;
    Ok(placement)
}

/// Resolve local placement independently of the host's sampled admission hold.
pub(super) fn resolve_local(pin: Option<&Placement>, preview: bool) -> io::Result<Placement> {
    let admission = Admission {
        preview,
        ..Admission::default()
    };
    resolve_local_with(pin, admission)
}

/// Resolve local placement for the startup writability probe.
pub(super) fn resolve_unheld() -> io::Result<Placement> {
    resolve_unheld_with(
        BuildConfig::local()?,
        env::var_os(FREE_PERCENT).as_deref(),
        &BuildMountProbe,
    )
}

fn resolve_unheld_with(
    config: BuildConfig,
    percent: Option<&OsStr>,
    probe: &impl MountProbe,
) -> io::Result<Placement> {
    // A question takes no turn, and no drive is passed over for being held.
    let admission = Admission {
        preview: true,
        unheld: true,
        ..Admission::default()
    };
    config.resolve_with(None, admission, percent, probe)
}

/// Resolve local build placement using the requested admission floor.
fn resolve_local_with(pin: Option<&Placement>, admission: Admission) -> io::Result<Placement> {
    BuildConfig::local()?.resolve_with(
        pin,
        admission,
        env::var_os(FREE_PERCENT).as_deref(),
        &BuildMountProbe,
    )
}

/// Admit on the receiving host, moving legacy pins onto configured build drives.
pub fn resolve_native(
    pin: Option<&Placement>,
    resume: bool,
    host: &str,
    checkout: Checkout<'_>,
) -> io::Result<Placement> {
    crate::disk_pressure::admit_beforehand(&|key| env::var_os(key), checkout)?;
    let config = BuildConfig::local()?;
    let admission = Admission {
        resume,
        ..Admission::default()
    };
    let placement = resolve_native_with(
        &config,
        pin,
        admission,
        host,
        env::var_os(FREE_PERCENT).as_deref(),
        &BuildMountProbe,
    )?;
    crate::disk_pressure::admit_placement(&placement, checkout)?;
    Ok(placement)
}

/// The build drive of a writer that is about to start, on a `probe` that reads each drive once
/// and whose samples refuse a drive without room for the start. A pin with room is kept unless
/// round-robin admission selects afresh. A `preview` takes no round-robin turn and refuses as
/// taking does. Only a host with no writer role in the registry and no build drive gets `None`.
pub(crate) fn start_build(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    pin: Option<&Placement>,
    host: &str,
    preview: bool,
    probe: &impl MountProbe,
) -> io::Result<Option<Placement>> {
    let config = BuildConfig::local_with(lookup)?;
    if preview && config.mounts.is_none() && !config.managed_writer {
        return Ok(None);
    }
    let admission = Admission {
        preview,
        ..Admission::default()
    };
    let percent = lookup(FREE_PERCENT);
    let listed = configured_mounts(config.mounts.as_deref()).unwrap_or_default();
    // A pinned drive the host still lists but that has no room is passed over; any other pin
    // goes on to admission, which refuses what it cannot keep. A filesystem that detached can
    // leave its directory behind on another one, so a short sample counts only while the mount
    // still has the pinned identity: otherwise the pin is lost and no other drive is taken.
    let mut full = false;
    if let Some((pin, mount)) = pin.and_then(|pin| Some((pin, pin.mount.as_ref()?))) {
        if let Some(index) = listed.iter().position(|path| path == mount) {
            full = match probe.sample(mount) {
                Err(error) if error.kind() == io::ErrorKind::StorageFull => true,
                Err(error) => return Err(error),
                Ok(space) => {
                    let policy = config.policy()?;
                    let share = free_share(percent.as_deref(), policy.is_some(), true)?;
                    !pin_room(share, policy.as_ref(), Some(index), space)
                }
            };
            if full {
                pin.validate_with(probe)?;
            }
        }
    }
    let pin = pin.filter(|_| !full);
    resolve_native_with(&config, pin, admission, host, percent.as_deref(), probe).map(Some)
}

/// Apply native admission to the receiving host's mount readings.
fn resolve_native_with(
    config: &BuildConfig,
    pin: Option<&Placement>,
    admission: Admission,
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
        if !admission.resume && config.policy()?.is_some_and(|policy| policy.round_robin()) {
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
    let admission = Admission {
        writer_floor: true,
        ..admission
    };
    config.resolve_with(retained, admission, percent, probe)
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
        Self::local_with(&|key| env::var_os(key))
    }

    /// Resolve the local host's build configuration from the supplied environment lookup.
    fn local_with(lookup: &dyn Fn(&str) -> Option<OsString>) -> io::Result<Self> {
        let home = lookup("HOME")
            .and_then(|value| value.into_string().ok())
            .unwrap_or_default();
        let config = lookup("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| (!home.is_empty()).then(|| Path::new(&home).join(".config")));
        let mut result = Self {
            host: lookup("PLANGRAPH_HOST_NAME").and_then(|value| value.into_string().ok()),
            #[cfg(target_os = "linux")]
            drives: Vec::new(),
            mounts: lookup(BUILD_MOUNTS).filter(|value| !value.is_empty()),
            policy: lookup(BUILD_POLICY).filter(|value| !value.is_empty()),
            managed_writer: false,
            selection: lookup(BUILD_SELECTION),
            state: crate::cleanup_policy::site_state_from(lookup).ok(),
        };
        #[cfg(all(target_os = "linux", debug_assertions, feature = "test-support"))]
        if result.mounts.is_none() {
            result.mounts =
                lookup(super::probe::TEST_BUILD_MOUNT).filter(|mount| Path::new(mount).is_dir());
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
            let paths =
                env::split_paths(mounts).map(|path| expand_home(&path.to_string_lossy(), &home));
            let mounts = env::join_paths(paths).map_err(io::Error::other)?;
            if result.mounts.as_ref() != Some(&mounts) {
                result.policy = None;
            }
            result.mounts = Some(mounts);
            if let Some(policy) = entry["env"][BUILD_POLICY].as_str() {
                result.policy = Some(policy.into());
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
                let mut generated = profile.env(&home, 0, &|_| None);
                if let Some(mounts) = generated.remove(BUILD_MOUNTS) {
                    result.mounts = Some(mounts.into());
                    result.policy = generated.remove(BUILD_POLICY).map(Into::into);
                }
                #[cfg(target_os = "linux")]
                {
                    result.drives = profile.drives;
                }
            }
        }
        Ok(result)
    }

    /// Resolve placement using the supplied free-space floor and mount probe.
    fn resolve_with(
        &self,
        pin: Option<&Placement>,
        admission: Admission,
        percent: Option<&OsStr>,
        probe: &impl MountProbe,
    ) -> io::Result<Placement> {
        self.resolve_with_cache(pin, admission, percent, probe, || {
            Ok(crate::cargo_cache::shared_cache_roots()?.remove(0))
        })
    }

    /// Resolve the selected cache, consulting the legacy target only for an unmounted host.
    fn resolve_with_cache(
        &self,
        pin: Option<&Placement>,
        admission: Admission,
        percent: Option<&OsStr>,
        probe: &impl MountProbe,
        legacy: impl FnOnce() -> io::Result<PathBuf>,
    ) -> io::Result<Placement> {
        let selection = self.selection.clone();
        let choice = Choice {
            new_writer: admission.writer_floor,
            preview: admission.preview,
            unheld: admission.unheld,
            state: self.state.clone(),
        };
        let rules = BuildRules {
            percent,
            policy: self.policy()?.map(|policy| choice.apply(policy)),
            rule: Selection::of_order(selection.and_then(|value| value.into_string().ok())),
        };
        resolve_with_policy(
            self.mounts.as_deref(),
            rules,
            pin,
            &choice,
            || {
                if self.managed_writer {
                    return Err(self.missing_mounts("local"));
                }
                legacy()
            },
            probe,
        )
    }

    /// Parse the drive rule and mount floors emitted together by the profile.
    fn policy(&self) -> io::Result<Option<DrivePolicy>> {
        self.policy
            .as_deref()
            .map(|value| {
                let count =
                    configured_mounts(self.mounts.as_deref()).map_or(0, |mounts| mounts.len());
                DrivePolicy::parse(value, count)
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
