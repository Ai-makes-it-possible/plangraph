//! Generate the ordered mount lists and paths consumed by host units.
use super::{
    home_form, windows_drive_letter, Drive, DriveRole, HostProfile, Selection, BUILD_POLICY,
    WORKTREE_POLICY,
};
use std::collections::BTreeMap;

/// Expand the home-relative prefix of a single path.
pub(crate) fn expand_home(value: &str, home: &str) -> String {
    match home_form(value).strip_prefix("$HOME/") {
        Some(rest) => format!("{}/{rest}", home.trim_end_matches(['/', '\\'])),
        None => value.to_owned(),
    }
}

impl HostProfile {
    /// The environment the host's units run with, from the profile, `home` substituted for `$HOME`
    /// and `~`. For a round-robin role the picks use `free_gb` and `cursor` as in [`pick`].
    pub fn env(
        &self,
        home: &str,
        cursor: u64,
        free_gb: &dyn Fn(&Drive) -> Option<u64>,
    ) -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        let native = self
            .drives
            .iter()
            .any(|drive| windows_drive_letter(&drive.path).is_some());
        for (key, policy_key, selection_key, role) in [
            (
                crate::cargo_build_target::BUILD_MOUNTS,
                BUILD_POLICY,
                crate::cargo_build_target::BUILD_SELECTION,
                DriveRole::Build,
            ),
            (
                crate::work_disks::WORKTREE_MOUNTS,
                WORKTREE_POLICY,
                crate::work_disks::WORKTREE_SELECTION,
                DriveRole::Worktree,
            ),
        ] {
            let drives = self.drives_for(role);
            if !drives.is_empty() && !(native && role == DriveRole::Build) {
                let mounts = drives
                    .iter()
                    .map(|drive| match windows_drive_letter(&drive.path) {
                        Some(letter) => format!("{}:/", char::from(letter)),
                        None => expand_home(&drive.path, home)
                            .trim_end_matches('/')
                            .to_owned(),
                    })
                    .collect::<Vec<_>>()
                    .join(if native { ";" } else { ":" });
                let selection = self.rule(role);
                let mut policy = selection.name().to_owned();
                for drive in drives {
                    policy.push(':');
                    policy.push_str(&drive.min_free_gb.to_string());
                }
                env.insert(key.into(), mounts);
                env.insert(policy_key.into(), policy);
                if matches!(selection, Selection::Ordered | Selection::Pinned) {
                    env.insert(selection_key.into(), selection.name().into());
                }
            }
        }
        let root = |role, tail: &str| {
            self.pick(role, cursor, free_gb)
                .map(|drive| match windows_drive_letter(&drive.path) {
                    Some(letter) => format!("{}:/{tail}", char::from(letter)),
                    None => format!("{}/{tail}", drive.path.trim_end_matches('/')),
                })
        };
        if let Some(path) = root(DriveRole::Build, "plangraph") {
            env.insert(
                "PLANGRAPH_CARGO_TARGET_DIR".into(),
                format!("{path}/cargo-target"),
            );
            env.insert(
                crate::compiler_cache::DIRECTORY.into(),
                format!("{path}/sccache"),
            );
        }
        if let Some(path) = root(DriveRole::Tmp, "plangraph/tmp") {
            if native {
                env.insert("TEMP".into(), path.clone());
                env.insert("TMP".into(), path.clone());
            }
            env.insert("TMPDIR".into(), path);
        }
        if let Some(path) = root(DriveRole::Cache, "plangraph/cache") {
            env.insert("XDG_CACHE_HOME".into(), path);
        }
        if let Some(slots) = self.pool_slots {
            env.insert("PLANGRAPH_POOL_SLOTS".into(), slots.to_string());
        }
        if let Some(places) = self.writer_limit() {
            env.insert("PLANGRAPH_WRITER_PLACES".into(), places.to_string());
        }
        if let Some(python) = &self.python_env {
            env.insert(
                "PREFLIGHT_PYTHON".into(),
                format!("{}/bin/python", python.trim_end_matches('/')),
            );
        }
        let rb = &self.rust_build;
        for (key, value) in [
            (
                crate::rust_build::ENV_INCREMENTAL,
                rb.incremental.map(|v| v.to_string()),
            ),
            (
                crate::rust_build::ENV_MIN_JOBS,
                rb.min_jobs.map(|v| v.to_string()),
            ),
            (crate::rust_build::ENV_DEBUG_INFO, rb.debug_info.clone()),
        ] {
            if let Some(value) = value {
                env.insert(key.into(), value);
            }
        }
        env.values_mut()
            .for_each(|value| *value = expand_home(value, home));
        env
    }

    /// `KEY="value"` lines for a systemd `EnvironmentFile=` (whose values are literal, so `home`
    /// is substituted), sorted by key.
    pub fn env_file(
        &self,
        home: &str,
        cursor: u64,
        free_gb: &dyn Fn(&Drive) -> Option<u64>,
    ) -> String {
        Self::render_env(&self.env(home, cursor, free_gb))
    }

    /// Render values for both systemd environment files and the shell-loaded host environment.
    pub fn render_env(env: &BTreeMap<String, String>) -> String {
        env.iter()
            .map(|(key, value)| {
                let quoted = value
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('$', "\\$")
                    .replace('`', "\\`");
                format!("{key}=\"{quoted}\"\n")
            })
            .collect()
    }
}
