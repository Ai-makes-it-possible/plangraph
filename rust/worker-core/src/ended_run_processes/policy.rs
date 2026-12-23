//! Parse explicit Linux process-reaping authority and host enrollment.
use super::{probes::ProbeFolder, processes::Process};
use crate::cleanup_policy;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    env, io,
    path::{Path, PathBuf},
};

pub(super) struct Policy {
    pub(super) roots: Vec<PathBuf>,
    pub(super) min_age: u64,
    pub(super) apply: bool,
    pub(super) orphans: Vec<OrphanEnrollment>,
    pub(super) self_pid: u32,
    /// Leg probe folders of this host, listed once per pass.
    pub(super) probes: Vec<ProbeFolder>,
    projects: cleanup_policy::Policy,
    #[cfg(test)]
    pub(super) fixture_paths: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OrphanEnrollment {
    pub(super) boot: String,
    pub(super) pid: u32,
    pub(super) start_ticks: u64,
    pub(super) outbox: Option<PathBuf>,
}

impl Policy {
    /// Validate the independent gate and all enrolled evidence before reading processes.
    pub(super) fn load() -> io::Result<Self> {
        let apply = match env::var("PG_ENDED_RUN_PROCESS_APPLY").as_deref() {
            Err(env::VarError::NotPresent) | Ok("0") => false,
            Ok("1") => true,
            _ => return Err(io::Error::other("invalid PG_ENDED_RUN_PROCESS_APPLY")),
        };
        let roots = crate::work_disks::configured_list(
            env::var_os("PG_ENDED_RUN_PROCESS_ROOTS").as_deref(),
        )
        .unwrap_or_default();
        let projects = if roots.is_empty() {
            cleanup_policy::Policy::from_entries(vec![])?
        } else {
            cleanup_policy::Policy::load()?
        };
        let min_age = match env::var("PG_ENDED_RUN_PROCESS_MIN_AGE_SECS") {
            Err(env::VarError::NotPresent) if roots.is_empty() => 0,
            Ok(age) => age
                .parse::<u64>()
                .ok()
                .filter(|age| *age > 0)
                .ok_or_else(|| io::Error::other("invalid PG_ENDED_RUN_PROCESS_MIN_AGE_SECS"))?,
            Err(env::VarError::NotPresent) => {
                return Err(io::Error::other(
                    "missing PG_ENDED_RUN_PROCESS_MIN_AGE_SECS",
                ))
            }
            Err(env::VarError::NotUnicode(_)) => {
                return Err(io::Error::other(
                    "invalid PG_ENDED_RUN_PROCESS_MIN_AGE_SECS",
                ))
            }
        };
        let orphans = match env::var("PG_ENDED_RUN_PROCESS_ORPHANS") {
            Err(env::VarError::NotPresent) => Vec::new(),
            Ok(value) => serde_json::from_str::<Vec<OrphanEnrollment>>(&value)
                .map_err(|_| io::Error::other("invalid PG_ENDED_RUN_PROCESS_ORPHANS"))?,
            _ => return Err(io::Error::other("invalid PG_ENDED_RUN_PROCESS_ORPHANS")),
        };
        let policy = Self {
            roots,
            min_age,
            apply,
            orphans,
            self_pid: std::process::id(),
            probes: Vec::new(),
            projects,
            #[cfg(test)]
            fixture_paths: false,
        };
        for root in &policy.roots {
            crate::automatic_reap::validate_hand_writer_root(root)
                .map_err(|_| io::Error::other("invalid PG_ENDED_RUN_PROCESS_ROOTS"))?;
            if policy.protected(root) {
                return Err(cleanup_policy::protected());
            }
        }
        let mut identities = BTreeSet::new();
        if policy.orphans.iter().any(|entry| {
            entry.pid <= 1
                || entry.start_ticks == 0
                || entry.boot.is_empty()
                || !identities.insert((entry.boot.as_str(), entry.pid, entry.start_ticks))
                || entry
                    .outbox
                    .as_ref()
                    .is_some_and(|outbox| !policy.enrolled(outbox))
        }) {
            return Err(io::Error::other("invalid enrolled orphan evidence"));
        }
        Ok(policy)
    }

    /// Match canonical absolute path components below an explicitly configured root, or in a
    /// listed probe folder.
    pub(super) fn enrolled(&self, path: &Path) -> bool {
        let rooted = self
            .roots
            .iter()
            .any(|root| path.starts_with(root) && path != root);
        let probe = self.probes.iter().any(|f| path.starts_with(&f.path));
        if !(rooted || probe) || self.protected(path) {
            return false;
        }
        #[cfg(test)]
        if self.fixture_paths {
            return true;
        }
        // A removed probe folder has no path left to resolve.
        if self.probes.iter().any(|f| f.removed && f.path == path) {
            return true;
        }
        path.canonicalize().is_ok_and(|resolved| resolved == path)
    }

    /// The probe folder any of these processes works in.
    pub(super) fn probe_of(&self, members: &[&Process]) -> Option<&ProbeFolder> {
        self.probes.iter().find(|folder| {
            members.iter().any(|p| {
                p.cwd
                    .as_deref()
                    .is_some_and(|cwd| cwd.starts_with(&folder.path))
            })
        })
    }

    /// Veto reserved paths and site-configured project names or path globs.
    pub(super) fn protected(&self, path: &Path) -> bool {
        cleanup_policy::Policy::contains_reserved_project_name(&path.to_string_lossy())
            || self.projects.protects_path(path)
    }

    #[cfg(test)]
    /// Build a policy for synthetic process paths.
    pub(super) fn fixture(root: PathBuf, apply: bool) -> Self {
        Self {
            roots: vec![root],
            min_age: 100,
            apply,
            orphans: Vec::new(),
            self_pid: u32::MAX,
            probes: Vec::new(),
            projects: cleanup_policy::Policy::from_entries(vec![]).unwrap(),
            fixture_paths: true,
        }
    }
}
