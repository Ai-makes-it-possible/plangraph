//! Choose the host for a host-run before staging its worktree.
use super::{remote_free_gb, remote_read, route, script, Request, SiteConfig};
use crate::site::config::HostRun;
use pg_worker_core::{
    admission::{ledger, live, HostReading, RunClass},
    host_profile::{
        home_form, read_drive_cursor, reserve_drive_cursor, DriveRole::Build, HostProfile,
        Selection,
    },
    hosts::{HostEntry, HostRegistry},
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(super) struct Destination<'a> {
    pub host: &'a HostEntry,
    pub prefix: Vec<String>,
    pub root: String,
    pub effective: HostRun,
    pub work: String,
    pub source: String,
    turn: Option<(PathBuf, u64)>,
}

pub(super) fn df_free_bytes(line: &str) -> Option<u64> {
    line.split_whitespace()
        .nth(3)?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}

impl Destination<'_> {
    /// Prepare and measure the checkout parent and the effective Cargo target on this host.
    fn inspect<'a>(
        host: &'a HostEntry,
        home: &Path,
        cfg: &SiteConfig,
        origin: Option<&str>,
        name: &str,
        reserved_turn: Option<u64>,
        reading: &mut HostReading,
    ) -> Result<Destination<'a>, String> {
        let prefix = route(host)?;
        let profile = crate::site::host_profile::load_for_host(home, cfg, &host.id)?;
        let root = profile
            .as_ref()
            .zip(origin)
            .and_then(|(profile, origin)| profile.checkout_for_origin(origin).map(|(_, path)| path))
            .or_else(|| host.repo(&cfg.host_run.repo).map(|repo| repo.root.as_str()))
            .ok_or_else(|| {
                format!(
                    "host {} has no repo {} in the registry",
                    host.id, cfg.host_run.repo
                )
            })?;
        let root = home_form(root);
        let project = origin
            .and_then(HostProfile::repo_of_origin)
            .unwrap_or(&cfg.host_run.repo);
        let mut effective = cfg.host_run.clone();
        let mut turn = None;
        if let Some(profile) = &profile {
            if let Some(bin) = profile.python_bin() {
                effective.path_prepend.insert(0, home_form(&bin));
            }
            if !profile.drives_for(Build).is_empty() {
                let cursor = if let Some(cursor) = reserved_turn {
                    cursor
                } else if profile.rule(Build) == Selection::RoundRobin {
                    let path = crate::paths::state(home)
                        .join("host-profile-cursor")
                        .join(format!("{}-{}", host.id, Build.name()));
                    let cursor = read_drive_cursor(&path)
                        .map_err(|error| format!("{} build drive cursor: {error}", host.id))?;
                    turn = Some((path, cursor));
                    cursor
                } else {
                    0
                };
                let drive = profile
                    .pick(Build, cursor, &|drive| remote_free_gb(&prefix, &drive.path))
                    .ok_or_else(|| {
                        format!("host profile: no build drive with room on {}", host.id)
                    })?;
                let path = home_form(&drive.path);
                effective.target_dir =
                    format!("{}/plangraph/cargo-target", path.trim_end_matches('/'));
            }
        }
        let work_root = script::work_root(&effective, project)?;
        let checkout = script::checkout_value(&root)?;
        let target = script::remote_value("target_dir", &effective.target_dir)?;
        let name = script::sh_quote(&format!("host-run-{name}"));
        let probe = format!(
            r#"set -e
cd {checkout}
{work_root}
case "$W" in /*) ;; *) W="$PWD/$W" ;; esac
W="$W"/{name}
T={target}
case "$T" in /*) ;; *) T="$W/$T" ;; esac
disk() {{
    local path=$1
    while [ ! -d "$path" ]; do
        [ ! -e "$path" ] && [ ! -L "$path" ] || return
        path=$(dirname -- "$path") || return
    done
    df -Pk -- "$path" 2>/dev/null | tail -n 1
}}
printf '%s\n%s\n%s\n%s\n' "$W" "$source" "$(disk "$W")" "$(disk "$T")"
"#
        );
        let result = remote_read(&prefix, &probe)?;
        let lines: Vec<_> = result.lines().collect();
        let [work, source @ ("host-profile" | "site-config"), work_disk, cargo_disk] =
            lines.as_slice()
        else {
            return Err("invalid host-run volume reading".into());
        };
        reading.work_free_bytes = df_free_bytes(work_disk);
        reading.cargo_free_bytes = df_free_bytes(cargo_disk);
        reading.work_floor_bytes = None;
        reading.work_drive = Some((*work).into());
        reading.cargo_drive = Some(effective.target_dir.clone());
        Ok(Destination {
            host,
            prefix,
            root,
            effective,
            work: (*work).into(),
            source: (*source).into(),
            turn,
        })
    }
}

/// Check the explicitly selected host or rank the registry's build-capable routes.
pub(super) fn choose<'a>(
    home: &Path,
    cfg: &SiteConfig,
    launch: &Request,
    registry: &'a HostRegistry,
    registry_path: &Path,
    origin: Option<&str>,
    name: &str,
) -> Result<Destination<'a>, String> {
    let pinned = launch.host.as_deref().or(cfg.host_run.host.as_deref());
    let hosts = if let Some(name) = pinned {
        vec![registry
            .resolve(name)
            .ok_or_else(|| format!("host {name} is not in the host registry"))?]
    } else {
        registry
            .hosts
            .iter()
            .filter(|host| host.repo(&cfg.host_run.repo).is_some())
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
    let mut destinations = BTreeMap::new();
    let inspect = |host, turn, reading: &mut HostReading| {
        Destination::inspect(host, home, cfg, origin, name, turn, reading)
    };
    for reading in &mut request.hosts {
        if reading.probe_error.is_some() || !reading.placement_open {
            continue;
        }
        let host = registry
            .resolve(&reading.host)
            .ok_or("measured host was not registered")?;
        match inspect(host, None, reading) {
            Ok(destination) => {
                destinations.insert(host.id.as_str(), destination);
            }
            Err(error) => reading.probe_error = Some(error),
        }
    }
    let choice = loop {
        let choice = ledger::preview(&state, &mut request).map_err(|error| error.to_string())?;
        let Some(id) = choice.host.as_deref() else {
            break choice;
        };
        let destination = destinations
            .get_mut(id)
            .ok_or("selected host volumes were not measured")?;
        let Some((path, expected)) = destination.turn.take() else {
            break choice;
        };
        let host = destination.host;
        let reading = request
            .hosts
            .iter_mut()
            .find(|reading| reading.host == id)
            .ok_or("selected host reading was lost")?;
        match reserve_drive_cursor(&path) {
            Ok(cursor) if cursor == expected => break choice,
            Ok(cursor) => match inspect(host, Some(cursor), reading) {
                Ok(confirmed) => *destination = confirmed,
                Err(error) => reading.probe_error = Some(error),
            },
            Err(error) => reading.probe_error = Some(format!("{id} build drive cursor: {error}")),
        }
    };
    live::record_observation(&state, &request, &choice, live::Observation::Start)
        .map_err(|error| error.to_string())?;
    if let Some(host) = choice.host {
        return destinations
            .remove(host.as_str())
            .ok_or_else(|| "selected host volumes were not measured".into());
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
