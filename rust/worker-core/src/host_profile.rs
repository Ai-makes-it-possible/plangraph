//! One profile per work host in `configuration/hosts/<host>.toml`: its drives with roles, order and
//! selection rule, its traits and its python environment. Placement, the build pool, host
//! readiness and `host-run` read the profile; the unit environment is generated from it.
use serde::Deserialize;
mod cpu;
pub(crate) mod drive_policy;
mod environment;
pub use drive_policy::{reserve_drive_cursor, Selection, BUILD_POLICY, WORKTREE_POLICY};
pub(crate) use environment::expand_home;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod drive_drift;
mod measure;
pub mod propose;
pub mod speed;
pub mod wsl_backing;
pub use drive_drift::{Drift, WslDisk};

/// What a drive is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveRole {
    Build,
    Worktree,
    Tmp,
    Cache,
}

impl DriveRole {
    pub const ALL: [DriveRole; 4] = [Self::Build, Self::Worktree, Self::Tmp, Self::Cache];

    pub fn name(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Worktree => "worktree",
            Self::Tmp => "tmp",
            Self::Cache => "cache",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drive {
    /// Absolute mount path; `~/` and `$HOME/` stand for the home directory of the host.
    pub path: String,
    pub roles: Vec<DriveRole>,
    /// Position in the host's drive order; unique within the profile.
    pub order: u32,
    #[serde(default = "default_drive_floor_gb")]
    pub min_free_gb: u64,
    /// Alarm when the drive holding build output has less than this many GiB free.
    pub alarm_free_gb: Option<u64>,
    /// Clear idle build output when the drive has less than this many GiB free.
    pub cleanup_free_gb: Option<u64>,
    /// Whether this drive is solid-state.
    #[serde(default)]
    pub ssd: bool,
    /// Backing file and logon task for a WSL-mounted drive.
    pub wsl: Option<WslDisk>,
    /// Why this drive is left out: no role uses it, no speed test writes to it, drift ignores
    /// it. The drive stays listed so it is known and not proposed again.
    pub exclude: Option<String>,
}

/// Match the built-in free-space floor when a drive profile omits its own.
fn default_drive_floor_gb() -> u64 {
    crate::work_disks::MIN_FREE_BYTES >> 30
}

/// What the host is, for placement beside its free CPU, RAM and disk.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Traits {
    pub arch: Option<String>,
    pub cpus: Option<u32>,
    pub ram_gb: Option<u32>,
    #[serde(default)]
    pub gpu: bool,
    /// Link class, e.g. `fast` or `slow`.
    pub net: Option<String>,
    #[serde(default)]
    pub low_power: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostProfile {
    pub host: String,
    /// Directory of the python environment the test tools live in (`bin/python` inside).
    pub python_env: Option<String>,
    /// Configured writer cap, independent of the hardware.
    pub max_writers: Option<u32>,
    /// Fleet limit, taking precedence over the legacy profile key.
    pub writer_places: Option<u32>,
    /// Projects admitted against their own limit rather than the fleet limit.
    #[serde(default)]
    pub project_writer_places: BTreeMap<String, u32>,
    /// Configured cargo pool size; wins over the cores-and-RAM rule.
    pub pool_slots: Option<u32>,
    /// Maximum one-minute load per available CPU before yielding new build jobs.
    pub cpu_load_threshold: Option<f64>,
    /// Maximum 60-second CPU stall percentage before yielding new writer or build starts.
    pub cpu_pressure_avg60_threshold: Option<f64>,
    #[serde(default)]
    pub traits: Traits,
    #[serde(default)]
    pub selection: BTreeMap<DriveRole, Selection>,
    #[serde(default)]
    pub drives: Vec<Drive>,
    /// Repository id -> the host's checkout of it, for `host-run` and readiness.
    #[serde(default)]
    pub checkouts: BTreeMap<String, String>,
    /// Keys of the repository's `[rust_build]` this host sets differently.
    #[serde(default)]
    pub rust_build: RustBuildOverride,
    /// The highest share of the host the fleet may take.
    pub fleet_share: Option<crate::fleet_share::Share>,
}

/// A host's own values of the repository's `[rust_build]`; absent keys keep the default.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RustBuildOverride {
    pub incremental: Option<bool>,
    pub min_jobs: Option<usize>,
    pub debug_info: Option<String>,
}

fn valid_host(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && id.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A path with no quoting or substitution characters; `$HOME/` may lead it and is the only `$`.
fn plain_path(value: &str) -> bool {
    let rest = value.strip_prefix("$HOME/").unwrap_or(value);
    !value.is_empty() && !rest.contains(['\n', '\r', '\0', '"', '`', '\\', '$'])
}

/// `~/x` as `$HOME/x`, the one home form a host's shell expands inside double quotes.
pub fn home_form(value: &str) -> String {
    match value.strip_prefix("~/") {
        Some(rest) => format!("$HOME/{rest}"),
        None => value.to_owned(),
    }
}

/// Accept absolute native drive roots while rejecting drive-relative paths.
pub(crate) fn windows_drive_letter(path: &str) -> Option<u8> {
    match path.as_bytes() {
        [letter, b':', b'/' | b'\\'] if letter.is_ascii_alphabetic() => {
            Some(letter.to_ascii_uppercase())
        }
        _ => None,
    }
}

impl HostProfile {
    /// Resolve the configured fleet limit while accepting profiles in migration.
    pub fn writer_limit(&self) -> Option<u32> {
        self.writer_places.or(self.max_writers)
    }

    /// Parse and schema-check a profile. The error names the first problem only.
    pub fn parse(text: &str) -> Result<Self, String> {
        let profile: Self = toml::from_str(text).map_err(|e| {
            format!(
                "host profile invalid: {}",
                e.message().lines().next().unwrap_or("")
            )
        })?;
        profile.validate()?;
        Ok(profile)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("host profile {} unreadable: {}", path.display(), e.kind()))?;
        Self::parse(&text)
    }

    fn validate(&self) -> Result<(), String> {
        if !valid_host(&self.host) {
            return Err(format!(
                "host profile: host id {:?} is not a registry id",
                self.host
            ));
        }
        if let Some(share) = &self.fleet_share {
            share.check_cores(self.traits.cpus)?;
        }
        if self.rust_build.min_jobs == Some(0) {
            return Err("host profile: rust_build.min_jobs must be at least 1".into());
        }
        if self
            .rust_build
            .debug_info
            .as_ref()
            .is_some_and(|mode| mode.chars().any(char::is_control))
        {
            return Err("host profile: rust_build.debug_info must be one line".into());
        }
        let (mut paths, mut orders) = (BTreeSet::new(), BTreeSet::new());
        let native = self
            .drives
            .iter()
            .any(|drive| windows_drive_letter(&drive.path).is_some());
        for drive in &self.drives {
            let letter = windows_drive_letter(&drive.path);
            let rooted = drive.path.starts_with('/')
                || drive.path.starts_with("~/")
                || drive.path.starts_with("$HOME/");
            if letter.is_some() != native
                || (!native && (!plain_path(&drive.path) || !rooted || drive.path == "/"))
            {
                return Err(format!(
                    "host profile: drive path {:?} is not a plain absolute path",
                    drive.path
                ));
            }
            if drive.roles.is_empty() {
                return Err(format!("host profile: drive {} has no role", drive.path));
            }
            if drive
                .exclude
                .as_ref()
                .is_some_and(|why| why.trim().is_empty() || why.chars().any(char::is_control))
            {
                return Err(format!(
                    "host profile: drive {} is excluded without a reason",
                    drive.path
                ));
            }
            if letter.is_none()
                && drive.path.contains(':')
                && drive
                    .roles
                    .iter()
                    .any(|role| matches!(role, DriveRole::Build | DriveRole::Worktree))
            {
                return Err(format!(
                    "host profile: drive {} contains the mount-list separator",
                    drive.path
                ));
            }
            if let Some(wsl) = &drive.wsl {
                wsl.validate(&drive.path)?;
            }
            let key = letter.map_or_else(
                || drive.path.trim_end_matches('/').to_owned(),
                |letter| format!("{}:/", char::from(letter)),
            );
            if !paths.insert(key) {
                return Err(format!(
                    "host profile: drive {} is listed twice",
                    drive.path
                ));
            }
            if !orders.insert(drive.order) {
                return Err(format!(
                    "host profile: drive order {} is used twice",
                    drive.order
                ));
            }
            if drive.min_free_gb > 100_000 {
                return Err(format!(
                    "host profile: min_free_gb of {} is not plausible",
                    drive.path
                ));
            }
            drive.validate_hygiene_limits()?;
        }
        for role in self.selection.keys() {
            if self.drives_for(*role).is_empty() {
                return Err(format!(
                    "host profile: selection for {} has no drive with that role",
                    role.name()
                ));
            }
        }
        if self.writer_limit().is_some_and(|count| count > 1024)
            || self
                .pool_slots
                .is_some_and(|count| !(1..=1024).contains(&count))
        {
            return Err(
                "host profile: writer_places are 0 to 1024 and pool_slots are 1 to 1024".into(),
            );
        }
        if self
            .project_writer_places
            .iter()
            .any(|(project, count)| !valid_host(project) || *count > 1024)
        {
            return Err("host profile: project_writer_places requires project ids and limits from 0 to 1024".into());
        }
        for (repo, path) in &self.checkouts {
            let rooted =
                path.starts_with('/') || path.starts_with("~/") || path.starts_with("$HOME/");
            if !crate::hosts::valid_repo_id(repo) || !plain_path(path) || !rooted {
                return Err(format!(
                    "host profile: checkout of {repo:?} is not a plain absolute path"
                ));
            }
        }
        if let Some(env) = &self.python_env {
            if !plain_path(env)
                || !(env.starts_with('/') || env.starts_with("~/") || env.starts_with("$HOME/"))
            {
                return Err(format!(
                    "host profile: python_env {env:?} is not a plain absolute path"
                ));
            }
        }
        Ok(())
    }

    /// The drives of `role` in their configured order.
    pub fn drives_for(&self, role: DriveRole) -> Vec<&Drive> {
        let mut drives: Vec<&Drive> = self
            .drives
            .iter()
            .filter(|d| d.roles.contains(&role) && d.exclude.is_none())
            .collect();
        drives.sort_by_key(|d| d.order);
        drives
    }

    pub fn rule(&self, role: DriveRole) -> Selection {
        self.selection.get(&role).copied().unwrap_or_default()
    }

    /// The drive for `role` under the profile's rule. `free_gb` measures a drive (`None` for a
    /// drive that is absent) and `cursor` is the running pick count that round-robin rotates by.
    /// A drive is eligible when it exists and holds at least its `min_free_gb`.
    pub fn pick(
        &self,
        role: DriveRole,
        cursor: u64,
        free_gb: &dyn Fn(&Drive) -> Option<u64>,
    ) -> Option<&Drive> {
        let all = self.drives_for(role);
        let eligible: Vec<_> = all
            .iter()
            .map(|d| free_gb(d).filter(|free| *free >= d.min_free_gb))
            .collect();
        self.rule(role).choose(&eligible, cursor).map(|i| all[i])
    }

    /// The repository id an origin URL names: its last path segment without `.git`.
    pub fn repo_of_origin(origin: &str) -> Option<&str> {
        let name = origin.trim().trim_end_matches(['/', '\\']);
        let name = name.strip_suffix(".git").unwrap_or(name);
        name.rsplit(['/', ':', '\\'])
            .next()
            .filter(|n| !n.is_empty())
    }

    /// The repository id and this host's checkout for a local checkout's origin, when the profile
    /// names one; the host's single default checkout would hold the wrong history.
    pub fn checkout_for_origin(&self, origin: &str) -> Option<(&str, &str)> {
        let repo = Self::repo_of_origin(origin)?;
        self.checkouts
            .get_key_value(repo)
            .map(|(id, path)| (id.as_str(), path.as_str()))
    }

    /// The directory holding the profile's python executables, for a `PATH` prefix.
    pub fn python_bin(&self) -> Option<String> {
        self.python_env
            .as_ref()
            .map(|env| format!("{}/bin", env.trim_end_matches('/')))
    }

    /// The path of this host's profile inside a checkout's configuration directory.
    pub fn path_in(checkout: &Path, host: &str) -> PathBuf {
        checkout
            .join("configuration/hosts")
            .join(format!("{host}.toml"))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod fill_tests;
#[cfg(test)]
mod tests;
