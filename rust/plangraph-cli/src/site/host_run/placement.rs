//! Choose the host for a host-run before staging its worktree.
use pg_worker_core::{
    admission::{live, RunClass},
    hosts::{HostEntry, HostRegistry},
};
use std::path::Path;

/// Check the explicitly selected host or rank the registry's build-capable routes.
pub(super) fn choose<'a>(
    registry: &'a HostRegistry,
    registry_path: &Path,
    pinned: Option<&str>,
    project: &str,
) -> Result<&'a HostEntry, String> {
    let hosts = if let Some(name) = pinned {
        vec![registry
            .resolve(name)
            .ok_or_else(|| format!("host {name} is not in the host registry"))?]
    } else {
        registry
            .hosts
            .iter()
            .filter(|host| host.repo(project).is_some())
            .collect()
    };
    let candidates: Vec<_> = hosts
        .into_iter()
        .filter(|host| !host.inventory_only())
        .map(|host| live::Candidate {
            host,
            last_resort: false,
            memory_floor_mb: None,
            require_windows_memory: false,
        })
        .collect();
    let state = pg_worker_core::spawn_state::resolve_state(None, |key| std::env::var_os(key))?;
    let fleet = live::Fleet::new(&state, registry, &candidates);
    let mut request = fleet
        .read(|id| live::local_probe(id, None, registry_path))
        .map_err(|error| error.to_string())?
        .request(RunClass::CargoTest);
    let choice = live::observe(&state, &mut request).map_err(|error| error.to_string())?;
    if let Some(host) = choice.host {
        return registry
            .resolve(&host)
            .ok_or_else(|| "selected host was not registered".into());
    }
    let refusals = choice
        .refusals
        .iter()
        .map(|row| format!("{}: {}", row.host, row.reason))
        .collect::<Vec<_>>()
        .join("; ");
    Err(format!(
        "placement_unavailable: {} ({refusals})",
        choice.reason
    ))
}
