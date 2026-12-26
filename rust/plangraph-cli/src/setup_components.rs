//! Inspect and repair the requirements declared in the installed deployment manifest.
use super::Mode;
use crate::deploy_manifest::{roles::resolve_host_roles, setup::SetupComponent, Manifest};
use pg_worker_core::{
    host_projection::config_dir,
    hosts::{HostRegistry, Os},
};
use std::{env, path::Path};

#[cfg(target_os = "linux")]
#[path = "setup_directory.rs"]
mod directory;

type Report = (i32, Vec<String>);
#[cfg(target_os = "linux")]
#[path = "setup_telemetry.rs"]
mod telemetry_setup;
#[cfg(target_os = "linux")]
use telemetry_setup::telemetry;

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
    Ok(Some(report))
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{super::fleet::row, Mode, Report};
    use crate::{
        deploy_manifest::setup::{Package, SetupComponent, SetupKind, SiteRequirement},
        land::app_token::open_key,
        site::config::{expand, SiteConfig},
    };
    use pg_worker_core::{
        env_check::find_cli,
        host_command::{capture, capture_with_output_prefix, child_stdin},
        hosts::HostEntry,
    };
    use std::{env, path::Path, process::Command, time::Duration};

    /// Dispatch a validated Linux requirement and retain only logical names and statuses.
    pub(super) fn run(
        home: &Path,
        config: &Path,
        host: &HostEntry,
        mode: Mode,
        component: &SetupComponent,
        report: &mut Report,
    ) {
        let name = &component.name;
        match &component.kind {
            SetupKind::Package { packages } => packages_report(report, name, packages, mode),
            SetupKind::SitePresence { requirements } => {
                site_report(report, name, home, requirements, mode);
            }
            SetupKind::Directory { setting } => {
                let (code, status) =
                    super::directory::directory_status(home, config, host, setting, mode);
                row(report, name, setting, status, code);
            }
            SetupKind::Telemetry {} => super::telemetry(home, mode, name, report),
            kind => {
                for (what, status, code) in super::super::fleet::run(home, config, host, mode, kind)
                {
                    row(report, name, &what, status, code);
                }
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Probe {
        Present,
        Missing,
        Failed,
    }

    /// Both the installed package state and its optional executable must be present.
    fn probe(package: &Package) -> Probe {
        let mut command = Command::new("dpkg-query");
        command.args(["-W", "-f=${db:Status-Status}", "--", &package.name]);
        match capture(&mut command, Duration::from_secs(5)) {
            Ok(output) if output.status.success() => {
                let installed = output.stdout.trim_ascii() == b"installed";
                let path = env::var_os("PATH");
                if installed
                    && package
                        .executable
                        .as_deref()
                        .is_none_or(|executable| find_cli(executable, path.as_deref()).is_some())
                {
                    Probe::Present
                } else {
                    Probe::Missing
                }
            }
            Ok(output) if output.status.code() == Some(1) => Probe::Missing,
            _ => Probe::Failed,
        }
    }

    /// Install the missing names in one apt transaction with bounded time and no prompts.
    fn install(packages: &[&str]) -> bool {
        let mut command = Command::new("apt-get");
        command
            .env("DEBIAN_FRONTEND", "noninteractive")
            .args([
                "-y",
                "--no-remove",
                "--reinstall",
                "-o",
                "DPkg::Lock::Timeout=0",
            ])
            .args(["install", "--"])
            .args(packages);
        capture_with_output_prefix(child_stdin(&mut command, None), Duration::from_secs(300), 0)
            .is_ok_and(|output| output.status.success())
    }

    /// Diagnose every package before any install and verify the resulting inventory on success.
    fn packages_report(report: &mut Report, name: &str, packages: &[Package], mode: Mode) {
        let before: Vec<_> = packages.iter().map(probe).collect();
        let missing: Vec<_> = packages
            .iter()
            .zip(&before)
            .filter_map(|(package, status)| {
                (*status == Probe::Missing).then_some(package.name.as_str())
            })
            .collect();
        let apply = mode == Mode::Apply && !missing.is_empty() && !before.contains(&Probe::Failed);
        let installed = apply && install(&missing);
        for (package, prior) in packages.iter().zip(before) {
            let (status, code) = match (prior, mode) {
                (Probe::Failed, _) => ("probe-failed", 2),
                (_, _) if installed => match (probe(package), prior) {
                    (Probe::Present, Probe::Missing) => ("installed", 0),
                    (Probe::Present, _) => ("ok", 0),
                    _ => ("incomplete", 2),
                },
                (Probe::Present, _) => ("ok", 0),
                (Probe::Missing, Mode::DryRun) => ("would-install", 0),
                (Probe::Missing, Mode::Apply) if apply => ("retry", 2),
                (Probe::Missing, _) => ("missing", 1),
            };
            row(report, name, &package.name, status, code);
        }
    }

    /// Check site presence without logging parser diagnostics or reading private key bytes.
    fn site_report(
        report: &mut Report,
        name: &str,
        home: &Path,
        requirements: &[SiteRequirement],
        mode: Mode,
    ) {
        let site = SiteConfig::load(home);
        for &requirement in requirements {
            let (status, code) = match &site {
                Err(_) => ("invalid-site-config", 1),
                Ok(site) => {
                    let app = &site.land_app;
                    let present = match requirement {
                        SiteRequirement::LandAppIssuer => app
                            .issuer
                            .as_deref()
                            .is_some_and(|id| !id.trim().is_empty()),
                        SiteRequirement::LandAppKeyFile => open_key(&expand(home, &app.key_file))
                            .is_ok_and(|(_, meta)| meta.len() > 0),
                    };
                    if present {
                        ("ok", 0)
                    } else {
                        (missing_input(mode), 1)
                    }
                }
            };
            row(report, name, requirement.name(), status, code);
        }
    }

    /// Operator-managed input has no automatic repair.
    pub(super) fn missing_input(mode: Mode) -> &'static str {
        if mode == Mode::Apply {
            "waiting"
        } else {
            "missing"
        }
    }
}
