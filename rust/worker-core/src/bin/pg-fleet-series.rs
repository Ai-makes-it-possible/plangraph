//! Collect and publish the minute readings for the registry of writer hosts.
use pg_worker_core::{fleet_collect, host_projection::config_dir, hosts::HostRegistry, ready_push};
use std::{env, io, path::PathBuf, process::ExitCode};

/// Report the version before resolving any host state, or collect a sample for the local identity.
fn run() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args == ["--version"] {
        println!("pg-fleet-series {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args != ["sample"] && args != ["push-ready"] {
        return Err(io::Error::other("usage: pg-fleet-series sample|push-ready"));
    }
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("home unavailable"))?;
    let registry =
        HostRegistry::load(&config_dir(&home).join("hosts.json")).map_err(io::Error::other)?;
    if args == ["push-ready"] {
        // The sweep's own unit ends with this step, so one dead host leaves a journal line only.
        let dir = home.join(".local/state/plangraph/host-ready");
        for (host, result) in ready_push::push(&dir, &registry, ready_push::ssh_put) {
            match result {
                Ok(count) => {
                    println!("pg-fleet-series: {host}: {count} readiness reports handed over")
                }
                Err(error) => {
                    eprintln!("pg-fleet-series: {host}: readiness hand-over failed: {error}")
                }
            }
        }
        return Ok(());
    }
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
    let sample = fleet_collect::collect_local(&registry, &state);
    let local_error = sample.as_ref().err().map(ToString::to_string);
    // Publish the local measurement before beginning remote reads.
    let sample = std::sync::Mutex::new(Some(sample));
    fleet_collect::publish_checked(
        &state,
        &registry,
        fleet_collect::precise_now,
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
    )?;
    local_error.map_or(Ok(()), |error| Err(io::Error::other(error)))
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
