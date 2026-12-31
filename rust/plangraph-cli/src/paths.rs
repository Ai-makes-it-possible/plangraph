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

/// Resolve the state directory for a captured command environment.
pub(crate) fn state_from_env(home: &Path, env: &BTreeMap<String, String>) -> PathBuf {
    env.get("XDG_STATE_HOME")
        .filter(|path| !path.is_empty())
        .map_or_else(|| home.join(".local/state"), PathBuf::from)
        .join("plangraph")
}

/// Resolve the spawner state: its own setting first, then the state directory.
pub(crate) fn spawn_state_from_env(home: &Path, env: &BTreeMap<String, String>) -> PathBuf {
    env.get("PLANGRAPH_SPAWN_STATE")
        .filter(|path| !path.is_empty())
        .map_or_else(|| state_from_env(home, env), PathBuf::from)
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

pub(crate) fn repo_relative(path: &str) -> &str {
    path.trim_start_matches("./").trim_end_matches('/')
}

/// Compare files and module directories on slash-delimited repository path boundaries.
pub(crate) fn paths_overlap(a: &str, b: &str) -> bool {
    let (a, b) = (repo_relative(a), repo_relative(b));
    a == b
        || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spawner's own setting wins; otherwise its state follows the state directory.
    #[test]
    fn spawner_state_follows_its_setting_then_the_state_directory() {
        let home = Path::new("/home/user");
        let env = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(
            spawn_state_from_env(home, &env(&[])),
            Path::new("/home/user/.local/state/plangraph")
        );
        assert_eq!(
            spawn_state_from_env(home, &env(&[("XDG_STATE_HOME", "/x")])),
            Path::new("/x/plangraph")
        );
        assert_eq!(
            spawn_state_from_env(
                home,
                &env(&[("XDG_STATE_HOME", "/x"), ("PLANGRAPH_SPAWN_STATE", "/s")])
            ),
            Path::new("/s")
        );
    }
}
