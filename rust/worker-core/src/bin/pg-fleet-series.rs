//! Collect and publish the minute readings for the registry of writer hosts.
use pg_worker_core::{fleet_collect, host_projection::config_dir, hosts::HostRegistry};
use std::{
    env,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    process::ExitCode,
};

/// Report the version before resolving any host state, or collect a sample for the local identity.
fn run() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args == ["--version"] {
        println!("pg-fleet-series {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let target = match args.as_slice() {
        [command] if command.to_str() == Some("sample") => None,
        [command, target]
            if command.to_str() == Some("observe")
                && target
                    .to_str()
                    .is_some_and(fleet_collect::valid_observer_id) =>
        {
            Some(target)
        }
        _ => {
            return Err(io::Error::other(
                "usage: pg-fleet-series sample | observe HOST-ID",
            ));
        }
    };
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
    let state = fleet_collect::state_path(&home, |key| {
        env::var_os(key).or_else(|| local.env.get(key).map(|value| value.as_str().into()))
    });
    if let Some(target) = target {
        let sample = observe(&registry, &state, target, fleet_collect::observe_local)?;
        return serde_json::to_writer(io::stdout().lock(), &sample).map_err(io::Error::other);
    }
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
                fleet_collect::peer(&registry, host)
            }
        },
        |host| fleet_collect::readiness(&home, &registry, host),
    )?;
    local_error.map_or(Ok(()), |error| Err(io::Error::other(error)))
}

/// Measure only this receiver using the same effective inventory root as the timer.
fn observe(
    registry: &HostRegistry,
    state: &Path,
    target: &OsStr,
    collect: impl FnOnce(&HostRegistry, &Path) -> io::Result<fleet_collect::Snapshot>,
) -> io::Result<fleet_collect::Snapshot> {
    let local = registry.self_host();
    if target.to_str() != Some(local.id.as_str()) {
        return Err(io::Error::other("collector registry identity mismatch"));
    }
    collect(registry, state)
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

/// The observation entry point accepts only this receiver's exact canonical ID.
#[cfg(test)]
#[test]
fn observer_measures_the_registered_receiver_only() {
    use serde_json::json;
    let state = tempfile::tempdir().unwrap();
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"FERN-ALIAS","hosts":[{
            "id":"fern","aliases":["fern-alias"],"transport":"local","os":"linux",
            "roles":["implement"],"state_dir":state.path(),"repos":{},
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,
                "max_sessions":1,"mem_floor_mb":1024},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1
        }]})
        .to_string(),
    )
    .unwrap();
    let inventory = state.path().join("effective");
    for target in ["fern-alias", "cedar", "FERN"] {
        let refused = observe(&registry, &inventory, OsStr::new(target), |_, _| {
            panic!("refused identity reached the local sampler")
        });
        assert_eq!(
            refused.unwrap_err().to_string(),
            "collector registry identity mismatch"
        );
    }
    let sample = observe(
        &registry,
        &inventory,
        OsStr::new("fern"),
        |registry, directory| {
            assert_eq!(registry.self_host().id, "fern");
            assert_eq!(directory, inventory);
            let row = json!({"probe":{"host_id":"fern","os":"linux","mem_total_mb":1,
            "mem_available_mb":1,"swap_total_mb":0,"swap_free_mb":0,"cpus":1,"ts_ms":1234567},
            "runs":0,"ready":0,"sessions":[],"top_rss":[],"state_disk_free_bytes":25});
            Ok(serde_json::from_value(row).unwrap())
        },
    )
    .unwrap();
    let row = serde_json::to_value(sample).unwrap();
    assert_eq!(row["probe"]["host_id"], "fern");
    assert_eq!(row["probe"]["ts_ms"], 1234567);
    assert_eq!(row["state_disk_free_bytes"], 25);
}
