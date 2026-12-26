//! Find the private data checkout that still holds the unported fleet tools.
use super::{Env, Options};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// The private data checkout: the flag, then the environment, then the host registry.
pub(super) fn resolve_data_dir(options: &Options, env: &Env) -> Result<PathBuf, String> {
    if let Some(dir) = &options.data_dir {
        return require_checkout_dir(dir, "--data-dir");
    }
    if let Some(dir) = &env.pg_data_dir {
        return require_checkout_dir(dir, "PG_DATA_DIR");
    }
    if let Some((repo_id, dir)) = data_dir_from_hosts_json(
        env.home.as_deref(),
        env.xdg_config_home.as_deref(),
        env.host_name.as_deref(),
    ) {
        return require_checkout_dir(&dir, &format!("hosts.json repos.{repo_id}.root"));
    }
    Err("private data checkout not found".to_string())
}

/// Refuse a data checkout that is not a directory.
fn require_checkout_dir(dir: &Path, source: &str) -> Result<PathBuf, String> {
    if dir.is_dir() {
        Ok(dir.to_path_buf())
    } else {
        Err(format!(
            "private data checkout ({source}) not found at {}",
            dir.display()
        ))
    }
}

/// The data checkout this host's registry entry names, when it names one unambiguously.
pub(super) fn data_dir_from_hosts_json(
    home: Option<&Path>,
    xdg_config_home: Option<&Path>,
    host_name: Option<&str>,
) -> Option<(String, PathBuf)> {
    let config_root = xdg_config_home
        .map(Path::to_path_buf)
        .or_else(|| home.map(|h| h.join(".config")))?;
    let raw = fs::read_to_string(config_root.join("plangraph/hosts.json")).ok()?;
    let registry: Value = serde_json::from_str(&raw).ok()?;
    let target = host_name
        .filter(|s| !s.is_empty())
        .or_else(|| registry.get("self")?.as_str())?;
    let hosts = registry.get("hosts")?.as_array()?;
    let host = hosts.iter().find(|entry| {
        let id_match = entry
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| id.eq_ignore_ascii_case(target));
        let alias_match = entry
            .get("aliases")
            .and_then(Value::as_array)
            .is_some_and(|aliases| {
                aliases
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|alias| alias.eq_ignore_ascii_case(target))
            });
        id_match || alias_match
    })?;
    let repos = host.get("repos")?.as_object()?;
    let candidates: Vec<(String, PathBuf)> = repos
        .iter()
        .filter(|(repo_id, _)| repo_id.as_str() != "plangraph")
        .filter_map(|(repo_id, entry)| {
            let root = entry.get("root")?.as_str().filter(|s| !s.is_empty())?;
            Some((repo_id.clone(), PathBuf::from(root)))
        })
        .collect();
    if let Some(found) = candidates
        .iter()
        .find(|(_, root)| root.join("router/bin").is_dir())
    {
        return Some(found.clone());
    }
    if candidates.len() == 1 {
        return candidates.into_iter().next();
    }
    None
}
