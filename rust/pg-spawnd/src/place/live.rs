use pg_worker_core::{
    admission::{live, shadow, RunClass},
    host_probe::{self, HostProbe},
    hosts::{HostEntry, HostRegistry},
    lockfile,
    run::{record_file::read_json, record_io::atomic_write_private},
    work_disks,
};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Read live placement flags and return the choice from the reserving dispatch path.
pub(super) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let mut flags = BTreeMap::new();
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return Err(super::USAGE.into());
        };
        if value.is_empty() || flags.insert(flag.as_str(), value.as_str()).is_some() {
            return Err(super::USAGE.into());
        }
    }
    let class = match flags.remove("--class") {
        Some("writer") => RunClass::Writer,
        Some("reviewer") => RunClass::Reviewer,
        Some("research") => RunClass::Research,
        Some("session") => RunClass::SessionAttended,
        _ => return Err(super::USAGE.into()),
    };
    let hosts = flags.remove("--hosts").ok_or(super::USAGE)?;
    let run = flags.remove("--run-id").ok_or(super::USAGE)?;
    let extra = flags.remove("--log").map(Path::new);
    if !flags.is_empty() {
        return Err(super::USAGE.into());
    }
    let state = state()?;
    let result = choose(&state, class, hosts, run, extra);
    match result {
        Ok(choice) => print_json(out, &choice),
        Err(error) => {
            let reason = format!("placement_unavailable: {error}");
            if let Err(log_error) = live::record_failure(&state, class, run, &reason) {
                eprintln!("placement decision log: {log_error}");
            }
            Err(reason)
        }
    }
}

/// Resolve the candidate list before probing any of its entries.
fn choose(
    state: &Path,
    class: RunClass,
    hosts: &str,
    run: &str,
    extra: Option<&Path>,
) -> Result<pg_worker_core::admission::Choice, String> {
    let registry = placement_registry()?;
    let mut ids = BTreeSet::new();
    let candidates = hosts
        .split(',')
        .map(|name| {
            registry
                .resolve(name)
                .filter(|host| ids.insert(&host.id))
                .map(candidate)
                .ok_or("unknown or duplicate placement candidate")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let fleet = live::Fleet::new(state, &registry, &candidates);
    live::place(
        &fleet,
        class,
        Some(run),
        |id| local_probe(id, &registry),
        extra,
    )
    .map_err(|error| error.to_string())
}

/// Collect once and publish the three shadow requests and the fleet's sweep receipt.
pub(super) fn refresh(out: &mut dyn Write) -> Result<(), String> {
    let state = state()?;
    let registry = placement_registry()?;
    let placement = state.join("placement");
    pg_worker_core::run::record_io::ensure_private_dir(&placement)
        .map_err(|error| error.to_string())?;
    let _lock = lockfile::lock_private(&placement.join("refresh.lock"), Duration::ZERO)
        .map_err(|error| format!("placement refresh lock: {error}"))?;
    let path = placement.join("readings.json");
    let previous = read_json(&path)
        .ok()
        .and_then(|value| serde_json::from_value(value).ok());
    let candidates: Vec<_> = registry
        .hosts
        .iter()
        .filter(|host| !host.inventory_only())
        .map(candidate)
        .collect();
    let readings = live::Fleet::new(&state, &registry, &candidates);
    let readings = readings
        .read(|id| local_probe(id, &registry))
        .map_err(|error| error.to_string())?;
    let sweep = readings.sweep(previous.as_ref());
    for (name, class) in [
        ("implement", RunClass::Writer),
        ("review", RunClass::Reviewer),
        ("research", RunClass::Research),
    ] {
        let request = readings.request(class);
        shadow::write_live(&state, name, &request).map_err(|error| error.to_string())?;
    }
    let bytes = serde_json::to_vec(&sweep).map_err(|error| error.to_string())?;
    atomic_write_private(&path, &bytes).map_err(|error| error.to_string())?;
    print_json(out, &sweep)
}

/// Read the same profile overlay that genconfig projects into the spawner's route views.
pub(super) fn placement_registry() -> Result<HostRegistry, String> {
    let home = std::env::home_dir().ok_or("missing home for placement profile lookup")?;
    let path = pg_worker_core::host_projection::config_dir(&home).join("hosts.json");
    live::registry_at(&path, &home)
}

/// Use the registered host's default candidate restrictions.
pub(super) fn candidate(host: &HostEntry) -> live::Candidate<'_> {
    live::Candidate {
        host,
        last_resort: false,
        memory_floor_mb: None,
        require_windows_memory: false,
    }
}

/// Use the same local probe for the live CLI and the refresh sweep.
pub(super) fn local_probe(id: &str, registry: &HostRegistry) -> Option<HostProbe> {
    let mut probe = host_probe::probe(id).ok()?;
    let state = run_state(registry).ok()?;
    measure(
        &mut probe,
        &state,
        registry,
        host_probe::ProbeVolumes::Configured,
    );
    Some(probe)
}

/// Enrich probe replies only for this computer, including a legacy local-only seat.
pub(crate) fn enrich_probe(probe: &mut HostProbe, volumes: host_probe::ProbeVolumes<'_>) {
    let registry = match std::env::var_os("PLANGRAPH_PROBE_REGISTRY") {
        Some(path) => HostRegistry::load(Path::new(&path)).or_else(|error| {
            let home = std::env::home_dir().ok_or_else(|| error.to_string())?;
            super::seat::registry::load(Path::new(&path), &home).and_then(
                |(registry, local_only)| {
                    local_only
                        .then_some(registry)
                        .ok_or_else(|| error.to_string())
                },
            )
        }),
        None => crate::worker_liveness::registry(),
    };
    if let Some(registry) = registry
        .ok()
        .filter(|registry| registry.self_host().id == probe.host_id)
    {
        if let Ok(state) = run_state(&registry) {
            measure(probe, &state, &registry, volumes);
            return;
        }
    }
    if let host_probe::ProbeVolumes::Checkout(path) = volumes {
        probe.read_checkout(path);
    }
}

/// Attach local run ownership and the disk selection the next native writer would use.
fn measure(
    probe: &mut HostProbe,
    state: &Path,
    registry: &HostRegistry,
    volumes: host_probe::ProbeVolumes<'_>,
) {
    let host = registry.self_host();
    probe.release = pg_worker_core::admission::release::for_local_host(host);
    let profile = serde_json::to_value(registry).ok().and_then(|raw| {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
        let cwd = std::env::current_dir().ok()?;
        crate::native_writer_policy::host_profile(
            &raw,
            Some(&host.id),
            Path::new(&home),
            Some(&cwd),
        )
        .ok()
        .flatten()
    });
    if let Some(profile) = profile {
        probe.writer_places = crate::native_writer_policy::writer_places(
            &profile,
            &json!(probe.cpus),
            &json!(probe.mem_total_mb),
        );
    }
    probe.writers_running = Some(
        crate::records::read_open_runs(state)
            .iter()
            .filter(|row| crate::native_writer_policy::live_writer(row))
            .count() as u64,
    );
    if let Ok(unbuilt) = crate::records::unbuilt_writers(state, None) {
        let checkout = host
            .repo("plangraph")
            .map(|repo| PathBuf::from(&repo.root))
            .or_else(|| std::env::current_dir().ok());
        probe.read_placement(&unbuilt, volumes, checkout.as_deref(), drive_environment);
    } else if let host_probe::ProbeVolumes::Checkout(path) = volumes {
        probe.read_checkout(path);
    }
}

/// Read only the known drive settings for an SSH caller without the service environment.
fn drive_environment() -> BTreeMap<String, String> {
    let file = std::env::var_os("PLANGRAPH_ENV_FILE")
        .map(PathBuf::from)
        .or_else(|| {
            Some(
                crate::worker_liveness::registry_path()
                    .ok()?
                    .with_file_name("plangraph.env"),
            )
        });
    let drive_values = file
        .and_then(|file| fs::read_to_string(file).ok())
        .and_then(|text| pg_worker_core::remote_steps::parse_env_file(&text).ok())
        .into_iter()
        .flatten()
        .filter(|(key, _)| work_disks::DRIVE_VARIABLES.contains(&key.as_str()))
        .collect::<BTreeMap<_, _>>();
    if drive_values.is_empty() {
        work_disks::manager_drive_variables(Instant::now() + Duration::from_millis(400))
    } else {
        drive_values
    }
}

/// Locate the coordinator's placement, readiness and reservation records.
fn state() -> Result<PathBuf, String> {
    crate::state::resolve_state(None, |key| std::env::var_os(key))
}

/// Resolve the local run inventory consistently for local and SSH probes.
pub(super) fn run_state(registry: &HostRegistry) -> Result<PathBuf, String> {
    let local = registry.self_host();
    match std::env::var_os("PLANGRAPH_SPAWN_STATE") {
        Some(path) if !path.is_empty() => Ok(path.into()),
        _ if !local.state_dir.is_empty() => Ok(PathBuf::from(&local.state_dir)),
        _ => state(),
    }
}

/// Write a single JSON response.
pub(super) fn print_json(out: &mut dyn Write, value: &impl Serialize) -> Result<(), String> {
    serde_json::to_writer(&mut *out, value).map_err(|error| error.to_string())?;
    writeln!(out).map_err(|error| error.to_string())
}
