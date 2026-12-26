//! Inspect and repair the requirements declared in the installed deployment manifest.
use super::Mode;
use crate::deploy_manifest::{roles::resolve_host_roles, setup::SetupComponent, Manifest};
use pg_worker_core::{
    host_projection::config_dir,
    hosts::{HostRegistry, Os},
};
use std::{env, path::Path};

type Report = (i32, Vec<String>);

/// Validate the whole inventory and the local identity before running any selected handlers.
pub(super) fn run(
    home: &Path,
    mode: Mode,
    name: Option<&str>,
) -> Result<Option<Report>, &'static str> {
    let manifest = Manifest::parse(include_str!("../../../deploy/manifest.toml"))
        .map_err(|_| "setup manifest refused invalid deployment inventory")?;
    let config = config_dir(home);
    let registry = HostRegistry::load(&config.join("hosts.json"))
        .map_err(|_| "setup host refused missing or invalid registry")?;
    let host = registry.self_host();
    if host.inventory_only() {
        return Err("setup host refused inventory-only identity");
    }
    if let Some(expected) = env::var_os("PLANGRAPH_HOST_NAME").filter(|name| !name.is_empty()) {
        if expected
            .to_str()
            .and_then(|name| registry.resolve(name))
            .is_none_or(|entry| entry.id != host.id)
        {
            return Err("setup host refused registry identity mismatch");
        }
    }
    let local_platform = match host.os {
        Os::Linux => cfg!(target_os = "linux"),
        Os::Windows => cfg!(windows),
    };
    if !local_platform {
        return Err("setup host refused registry platform mismatch");
    }
    let configured = env::var("PG_HOST_ROLES").ok();
    let roles = resolve_host_roles(&config, configured.as_deref())
        .map_err(|_| "setup host refused invalid deployment roles")?;
    if name == Some("fleet-msg") {
        return Ok(Some(sender(home, &host.id, mode)));
    }
    let selected = match name {
        None => manifest.setup_component.as_slice(),
        Some(name) => match manifest.setup_component(name) {
            Some(component) => std::slice::from_ref(component),
            None => return Ok(None),
        },
    };
    let applies = |component: &SetupComponent| component.applies(host, &roles);
    if !cfg!(target_os = "linux") && selected.iter().any(applies) {
        return Err("setup host refused unsupported component");
    }
    let mut report = Report::default();
    for component in selected {
        if !applies(component) {
            report.1.push(format!("{} out-of-scope", component.name));
        } else {
            #[cfg(target_os = "linux")]
            linux::run(home, &config, host, mode, component, &mut report);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = mode;
    if name.is_none() {
        let (code, rows) = sender(home, &host.id, mode);
        report.0 = report.0.max(code);
        report.1.extend(rows);
    }
    Ok(Some(report))
}

/// Add the deployed sender's startup check to local fleet setup without running a live send.
fn sender(home: &Path, host: &str, mode: Mode) -> Report {
    if mode == Mode::DryRun {
        let action = if cfg!(unix) {
            "would check sender and install a missing launcher during apply"
        } else {
            "would check sender"
        };
        return (0, vec![format!("fleet-msg {host} {action}")]);
    }
    #[cfg(unix)]
    if mode == Mode::Apply {
        if let Err(error) = crate::fleet_client::setup_apply(home) {
            return (2, vec![format!("fleet-msg {host} setup: {error}")]);
        }
    }
    match crate::fleet_client::setup_status(home, host) {
        Ok(()) => (0, vec![format!("fleet-msg {host} ok")]),
        Err(error) => (1, vec![error]),
    }
}

#[cfg(target_os = "linux")]
#[path = "setup_components_linux.rs"]
mod linux;
