//! The host roles of this machine: where they are read from and how a typo is refused.
use super::ROLES;
use std::collections::BTreeSet;
use std::path::Path;

/// The roles of this host: `PG_HOST_ROLES` (comma or space separated), else the words of
/// `<config>/plangraph/host-roles`. Unknown words are an error, so a typo never silently drops a role.
pub fn host_roles(
    env_value: Option<&str>,
    file_text: Option<&str>,
) -> Result<BTreeSet<String>, String> {
    let text = match (env_value.filter(|v| !v.trim().is_empty()), file_text) {
        (Some(v), _) => v,
        (None, Some(f)) => f,
        (None, None) => "",
    };
    let mut roles = BTreeSet::new();
    for word in text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|w| !w.is_empty())
    {
        if !ROLES.contains(&word) {
            return Err(format!(
                "unknown host role {word:?} (roles: {})",
                ROLES.join(", ")
            ));
        }
        roles.insert(word.to_owned());
    }
    Ok(roles)
}

/// Read local overrides, falling back to the local host's deploy roles in the registry.
pub fn this_host_roles(config_dir: &Path) -> Result<BTreeSet<String>, String> {
    let configured = std::env::var("PG_HOST_ROLES").ok();
    if configured
        .as_ref()
        .is_some_and(|value| !value.trim().is_empty())
    {
        return host_roles(configured.as_deref(), None);
    }
    match std::fs::read_to_string(config_dir.join("host-roles")) {
        Ok(roles) => return host_roles(None, Some(&roles)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("host-roles: {error}")),
    }
    let path = config_dir.join("hosts.json");
    if !path
        .try_exists()
        .map_err(|error| format!("hosts.json: {error}"))?
    {
        return Ok(BTreeSet::new());
    }
    let registry = pg_worker_core::hosts::HostRegistry::load(&path)
        .map_err(|error| format!("hosts.json: {error}"))?;
    host_roles(
        registry
            .self_host()
            .env
            .get("PG_HOST_ROLES")
            .map(String::as_str),
        None,
    )
}
