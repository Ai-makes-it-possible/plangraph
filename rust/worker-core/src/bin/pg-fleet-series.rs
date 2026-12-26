//! Collect and publish the minute readings for the registry of writer hosts.
use pg_worker_core::{fleet_collect, host_projection::config_dir, hosts::HostRegistry};
use std::{env, io, path::PathBuf, process::ExitCode};

/// Resolve the configured local identity before collecting a sample or starting any remote read.
fn run() -> io::Result<()> {
    if !env::args_os().skip(1).eq(["sample"]) {
        return Err(io::Error::other("usage: pg-fleet-series sample"));
    }
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("home unavailable"))?;
    let registry =
        HostRegistry::load(&config_dir(&home).join("hosts.json")).map_err(io::Error::other)?;
    let local = registry.self_host();
    if let Some(expected) = env::var("PLANGRAPH_HOST_NAME")
        .ok()
        .filter(|s| !s.is_empty())
    {
        if registry
            .resolve(&expected)
            .is_none_or(|entry| entry.id != local.id)
        {
            return Err(io::Error::other("collector registry identity mismatch"));
        }
    }
    let state = fleet_collect::state_path(&home, |key| env::var_os(key));
    let sample = fleet_collect::collect_local(local, &state);
    // The local measurement is already published before any remote read starts. If peers
    // fire at the same instant, readers can still use their last fresh physical reading.
    let sample = std::sync::Mutex::new(Some(sample));
    fleet_collect::publish(
        &state,
        &registry,
        fleet_collect::now,
        |host| {
            if host.id == local.id {
                sample
                    .lock()
                    .expect("local sample lock")
                    .take()
                    .expect("one local host")
            } else {
                fleet_collect::peer(host)
            }
        },
        |host| fleet_collect::readiness(&home, &registry, host),
    )
}

/// Report sampler failures to the unit journal and give systemd a failing exit status.
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pg-fleet-series: {error}");
            ExitCode::FAILURE
        }
    }
}
