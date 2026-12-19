//! Install the Linux watchdog family from the same manifest templates as host-sync.
use super::{unit_templates, Manifest};
use std::{fs, path::Path, process::Command, time::Duration};

/// Render the watchdog and its optional host probe, then enable the watchdog schedule.
pub fn install(repo: &Path, python: &Path, destination: &Path) -> Result<String, String> {
    let repo = repo.canonicalize().map_err(|error| error.to_string())?;
    let manifest = Manifest::load_from_repo(&repo)?;
    let installer = manifest
        .unit
        .iter()
        .find(|unit| unit.name == "stall-watchdog")
        .and_then(|unit| unit.installer.as_ref())
        .ok_or("stall-watchdog installer missing from deploy manifest")?;
    let plan = unit_templates::select(&manifest, &installer.renders)?;
    fs::create_dir_all(destination).map_err(|error| error.to_string())?;
    for (name, source) in plan.files {
        let template =
            fs::read_to_string(repo.join(source)).map_err(|error| format!("{name}: {error}"))?;
        let rendered = unit_templates::render(&template, &repo, python)?;
        crate::atomic::write(&destination.join(name), rendered.as_bytes())
            .map_err(|error| error.to_string())?;
    }
    let home = std::env::var_os("HOME").ok_or("HOME is required for watchdog installation")?;
    let config = pg_worker_core::host_profile::HostProfile::config_directory(Path::new(&home));
    let env = fs::read_to_string(config.join("watchdog.env")).unwrap_or_default();
    let configured = env
        .lines()
        .filter_map(|line| pg_worker_core::remote_steps::parse_env_file(line).ok())
        .flatten()
        .collect::<std::collections::BTreeMap<_, _>>();
    let control = |args: &[&str]| {
        pg_worker_core::host_command::output(
            Command::new("systemctl").arg("--user").args(args),
            Duration::from_secs(60),
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    };
    control(&["daemon-reload"])?;
    if !["PLANGRAPH_PROBE_HOSTS", "PLANGRAPH_PROBE_NOTIFY_CMD"]
        .iter()
        .all(|key| {
            configured
                .get(*key)
                .is_some_and(|value| !value.trim().is_empty())
        })
    {
        control(&["disable", "--now", "plangraph-remote-probe.timer"])?;
    }
    control(&["enable", "--now", &installer.enable])?;
    Ok(format!("installed {}", installer.enable))
}
