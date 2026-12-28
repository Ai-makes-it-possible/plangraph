use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// Resolve the configuration directory for a captured command environment.
pub(crate) fn config_from_env(home: &Path, env: &BTreeMap<String, String>) -> PathBuf {
    pg_worker_core::host_projection::config_dir_with_xdg(
        home,
        env.get("XDG_CONFIG_HOME").map(OsStr::new),
    )
}

pub fn state(home: &Path) -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            if cfg!(windows) {
                std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
            } else {
                None
            }
        })
        .unwrap_or_else(|| home.join(".local/state"))
        .join("plangraph")
}

pub(crate) use pg_worker_core::feeder::scope::{paths_overlap, repo_relative};
