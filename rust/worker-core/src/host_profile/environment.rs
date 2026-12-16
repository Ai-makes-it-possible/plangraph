//! Environment projection shared by host setup and rollout.
use super::{home_form, Drive, DriveRole, HostProfile, Selection};
use std::collections::BTreeMap;

/// `$HOME/` and `~/` replaced by `home` at the start of every `:`-separated entry.
fn expand_home(value: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    value
        .split(':')
        .map(|entry| match home_form(entry).strip_prefix("$HOME/") {
            Some(rest) => format!("{home}/{rest}"),
            None => entry.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(":")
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
        let list = |role: DriveRole| {
            self.drives_for(role)
                .iter()
                .map(|d| d.path.trim_end_matches('/').to_owned())
                .collect::<Vec<_>>()
        };
        for (key, selection, role) in [
            (
                crate::cargo_build_target::BUILD_MOUNTS,
                crate::cargo_build_target::BUILD_SELECTION,
                DriveRole::Build,
            ),
            (
                crate::work_disks::WORKTREE_MOUNTS,
                crate::work_disks::WORKTREE_SELECTION,
                DriveRole::Worktree,
            ),
        ] {
            let mounts = list(role);
            if !mounts.is_empty() {
                env.insert(key.into(), mounts.join(":"));
                let rule = self.rule(role);
                if matches!(rule, Selection::Ordered | Selection::Pinned) {
                    env.insert(selection.into(), rule.name().into());
                }
            }
        }
        let root = |role, tail: &str| {
            self.pick(role, cursor, free_gb)
                .map(|d| format!("{}/{tail}", d.path.trim_end_matches('/')))
        };
        if let Some(path) = root(DriveRole::Build, "plangraph/cargo-target") {
            env.insert("PLANGRAPH_CARGO_TARGET_DIR".into(), path);
        }
        if let Some(path) = root(DriveRole::Tmp, "plangraph/tmp") {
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

    /// Render values shared by a systemd EnvironmentFile and the shell-loaded host environment.
    pub fn render_env(env: &BTreeMap<String, String>) -> String {
        env.iter()
            .map(|(key, value)| {
                let value = value
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('$', "\\$")
                    .replace('`', "\\`");
                format!("{key}=\"{value}\"\n")
            })
            .collect()
    }
}
