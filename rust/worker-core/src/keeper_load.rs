//! The keeper host takes no new seat or build while its one-minute load per core is at the bound
//! of its host profile. The refusal names the hosts whose last readiness sweep has room.
use crate::host_probe::{self, CpuHeadroom, DEFAULT_CPU_LOAD_THRESHOLD};
use crate::host_profile::HostProfile;
use crate::hosts::{HostEntry, HostRegistry};
use crate::{roles, worker_host};
use std::path::Path;

/// A readiness row older than this says nothing about room.
const READY_MAX_AGE_S: i64 = 600;

/// Where the facts of this host are read.
pub struct Places<'a> {
    pub config: &'a Path,
    pub home: &'a Path,
    pub state: &'a Path,
    pub proc_root: &'a Path,
}

/// Why this host takes no new seat or build now; `None` on a host without the keeper role or
/// below its bound. A role or load that cannot be read refuses.
pub fn refusal(places: &Places<'_>, configured_roles: Option<&str>) -> Option<String> {
    verdict(places, configured_roles)
        .unwrap_or_else(|error| Some(format!("keeper_load_unknown: {error}")))
}

fn verdict(places: &Places<'_>, configured: Option<&str>) -> Result<Option<String>, String> {
    let path = places.config.join("hosts.json");
    // Roles named on the host decide alone, else its own registry entry.
    let roles = match roles::configured_host_roles(places.config, configured)? {
        Some(roles) => roles,
        None => roles::own_entry_roles(&path)?,
    };
    if !roles.contains("keeper") {
        return Ok(None);
    }
    let registry = path
        .try_exists()
        .and_then(|exists| {
            exists
                .then(|| HostRegistry::load(&path).map_err(std::io::Error::other))
                .transpose()
        })
        .map_err(|error| format!("hosts.json: {error}"))?;
    let this = registry.as_ref().map(HostRegistry::self_host);
    let id = this.map_or("this host", |host| host.id.as_str());
    let bound = this
        .and_then(|host| Some((host, host.repo("plangraph")?)))
        .map_or(DEFAULT_CPU_LOAD_THRESHOLD, |(host, repo)| {
            HostProfile::placement_cpu_threshold(Path::new(&repo.root), &host.id, None)
        });
    let load = host_probe::probe_load_optional(id, places.proc_root)
        .ok()
        .and_then(|probe| CpuHeadroom::new(probe.load1, probe.cpus as u64, None))
        .map(|cpu| cpu.load_per_core);
    if load.is_some_and(|load| load < bound) {
        return Ok(None);
    }
    let rooms = match &registry {
        Some(registry) => with_room(places, registry, id),
        None => Vec::new(),
    };
    let rooms = if rooms.is_empty() {
        "none reports room".to_owned()
    } else {
        rooms.join(", ")
    };
    Ok(match load {
        None => Some(format!(
            "keeper_load_unknown: the load of {id} cannot be read; hosts with room: {rooms}"
        )),
        Some(load) => Some(format!(
            "keeper_load: {id} load per core {load:.2} is at or above {bound:.2}; \
             hosts with room: {rooms}"
        )),
    })
}

/// Suggest only workers that can accept remote placement and report fresh readiness.
fn with_room(places: &Places<'_>, registry: &HostRegistry, own: &str) -> Vec<String> {
    registry
        .hosts
        .iter()
        .filter(|host| {
            host.id != own
                && !host.inventory_only()
                && !host.orchestration_only
                && host.remote_placement
                && host.ssh_route().is_some()
        })
        .filter(|host| {
            roles::registry_host_roles(host).is_ok_and(|roles| !roles.contains("keeper"))
        })
        .filter(|host| worker_host::placement_refusal(places.state, &host.id).is_none())
        .filter(|host| ready(places.home, host))
        .map(|host| host.id.clone())
        .collect()
}

fn ready(home: &Path, host: &HostEntry) -> bool {
    let path = home
        .join(".local/state/plangraph/host-ready")
        .join(format!("{}.json", host.id));
    let Some(row) = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    else {
        return false;
    };
    let fresh = row["checked_at"]
        .as_str()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .is_some_and(|at| {
            let age = chrono::Utc::now().timestamp() - at.timestamp();
            (0..=READY_MAX_AGE_S).contains(&age)
        });
    fresh && row["host"] == host.id.as_str() && row["ok"] == true
}
