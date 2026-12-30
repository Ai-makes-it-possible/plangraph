//! Collect observations and read published readiness over the registry's SSH and WSL routes.
use super::{has_deploy_role, CheckedReadiness, Observation, Readiness, Snapshot};
use crate::{
    admission::{check_host_ready, Capabilities, HostReadyError},
    host_command,
    hosts::{valid_id, HostEntry, HostRegistry, Os},
    run::record_file::{read_json, ReadError},
};
use chrono::{DateTime, Utc};
use serde::{de::IgnoredAny, Deserialize};
use serde_json::Value;
use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr},
    path::Path,
    time::{Duration, Instant},
};

const READ_LIMIT: Duration = Duration::from_secs(5);
const REMOTE_TIMEOUT: &str = "exec /usr/bin/timeout --signal=KILL 4s";
const CONTROLLER: &str = "PG_FLEET_READY_CONTROLLER";

/// Request a current local observation through the peer's existing route.
pub fn peer(registry: &HostRegistry, host: &HostEntry) -> io::Result<Snapshot> {
    if !valid_id(&host.id) {
        return Err(io::Error::other("invalid peer identity"));
    }
    let request = format!("~/.local/bin/pg-fleet-series observe {}", host.id);
    parse_snapshot(&read_ssh(registry, host, &request)?)
}

/// Decode typed fields separately so an out-of-range number has a schema location.
fn parse_snapshot(bytes: &[u8]) -> io::Result<Snapshot> {
    #[derive(Deserialize)]
    struct StateDisk {
        state_disk_free_bytes: Option<u64>,
    }
    if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return Err(snapshot_error(
            bytes,
            "invalid peer snapshot schema at root",
        ));
    }
    let observation = serde_json::from_slice::<Observation>(bytes).map_err(|error| {
        snapshot_error(
            bytes,
            &format!(
                "invalid peer snapshot schema in observation at line {}, column {}",
                error.line(),
                error.column()
            ),
        )
    })?;
    let disk = serde_json::from_slice::<StateDisk>(bytes).map_err(|_| {
        snapshot_error(
            bytes,
            "invalid peer snapshot schema at state_disk_free_bytes",
        )
    })?;
    Ok(Snapshot {
        observation,
        state_disk_free_bytes: disk.state_disk_free_bytes,
    })
}

/// Check JSON grammar independently of numeric representation and suppress payload values.
fn snapshot_error(bytes: &[u8], schema: &str) -> io::Error {
    let reason = match serde_json::from_slice::<IgnoredAny>(bytes) {
        Err(error) => format!(
            "invalid peer snapshot JSON at line {}, column {}",
            error.line(),
            error.column()
        ),
        Ok(_) => schema.to_owned(),
    };
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

/// Use the readiness timer's existing results, locally or from the registry's controller.
/// Keep the original check time so a new collector pass cannot renew old capabilities.
pub fn readiness(
    home: &Path,
    registry: &HostRegistry,
    host: &HostEntry,
) -> Result<CheckedReadiness, String> {
    readiness_with(home, registry, host, Utc::now, |controller, relative| {
        read_ssh(registry, controller, &format!("cat -- ~/{relative}"))
    })
}

/// Resolve and validate existing evidence at the time each report finishes reading.
fn readiness_with(
    home: &Path,
    registry: &HostRegistry,
    host: &HostEntry,
    clock: impl Fn() -> DateTime<Utc>,
    read_controller: impl FnOnce(&HostEntry, &str) -> io::Result<Vec<u8>>,
) -> Result<CheckedReadiness, String> {
    if !valid_id(&host.id) {
        return Err("invalid host-ready identity".into());
    }
    let relative = format!(".local/state/plangraph/host-ready/{}.json", host.id);
    let local_error = match read_json(&home.join(&relative)) {
        Ok(row) => match parse_ready(&row, host, clock()) {
            Ok(ready) => return Ok(ready),
            Err(error @ HostReadyError::Failed(_)) => return Err(error.to_string()),
            Err(error) => error.to_string(),
        },
        Err(ReadError::Missing) => "missing host-ready report".into(),
        Err(ReadError::Invalid) => "unreadable host-ready report".into(),
    };
    let remote = controller(registry).and_then(|controller| {
        let bytes = read_controller(controller, &relative).map_err(|err| err.to_string())?;
        let row =
            serde_json::from_slice(&bytes).map_err(|_| "invalid host-ready JSON".to_owned())?;
        parse_ready(&row, host, clock()).map_err(|err| err.to_string())
    });
    remote.map_err(|error| format!("local: {local_error}; controller: {error}"))
}

/// Prefer the worker's explicit registry selection, or require one keeper declaration.
fn controller(registry: &HostRegistry) -> Result<&HostEntry, String> {
    let local = registry.self_host();
    let mut candidates = registry
        .hosts
        .iter()
        .filter(|entry| match local.env.get(CONTROLLER) {
            Some(name) if !name.trim().is_empty() => std::iter::once(&entry.id)
                .chain(&entry.aliases)
                .any(|alias| crate::hosts::same_name(alias, name)),
            Some(_) => false,
            None => has_deploy_role(entry, "keeper"),
        });
    let selected = candidates
        .next()
        .ok_or_else(|| "no registered readiness controller".to_owned())?;
    if candidates.next().is_some() {
        return Err("ambiguous readiness controller".into());
    }
    ssh_command(registry, selected).map_err(|error| error.to_string())?;
    Ok(selected)
}

/// Compare authorized endpoint spellings and refuse known local or loopback routes.
fn ssh_command(registry: &HostRegistry, host: &HostEntry) -> io::Result<std::process::Command> {
    let local = registry.self_host();
    if host.id == local.id {
        return Err(io::Error::other("refusing self SSH"));
    }
    if host.os != Os::Linux {
        return Err(io::Error::other("no POSIX or WSL guest route"));
    }
    let route = host
        .ssh_route()
        .ok_or_else(|| io::Error::other("no SSH route"))?;
    let endpoint = ssh_endpoint(&route);
    let local_target = local.ssh_target.as_deref().map(ssh_endpoint);
    if endpoint
        .split('.')
        .next()
        .is_some_and(|label| label.eq_ignore_ascii_case("localhost"))
        || endpoint
            .parse::<Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified())
        || endpoint.parse::<Ipv6Addr>().is_ok_and(|ip| {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|ip| ip.is_loopback() || ip.is_unspecified())
        })
        || registry
            .resolve(endpoint)
            .is_some_and(|entry| entry.id == local.id)
        || local_target.is_some_and(|target| endpoint.eq_ignore_ascii_case(target))
    {
        return Err(io::Error::other("refusing self SSH"));
    }
    let mut command = host_command::ssh(&route)?;
    if let Some(distro) = host.wsl_distro.as_deref() {
        command.args(host_command::wsl_exec(distro, None)?);
    }
    Ok(command)
}

/// Extract the endpoint spelling from a configured user-qualified SSH destination.
fn ssh_endpoint(route: &str) -> &str {
    route
        .rsplit('@')
        .next()
        .unwrap_or(route)
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
}

/// Bound the SSH call and the far-side command, including inside the WSL guest.
fn read_ssh(registry: &HostRegistry, host: &HostEntry, request: &str) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + READ_LIMIT;
    let mut command = ssh_command(registry, host)?;
    let script = format!("{REMOTE_TIMEOUT} {request}");
    if host.wsl_distro.is_some() {
        command.args(["sh", "-c", &format!("\"{script}\"")]);
    } else {
        command.arg(script);
    }
    host_command::output_before(&mut command, READ_LIMIT, Some(deadline))
}

/// Retain only readiness fields that the shared chooser actually uses as evidence.
fn parse_ready(
    row: &Value,
    host: &HostEntry,
    now: DateTime<Utc>,
) -> Result<CheckedReadiness, HostReadyError> {
    let checked = check_host_ready(row, &host.id, now, None)?;
    let checked_at = u64::try_from(checked.timestamp()).map_err(|_| HostReadyError::InvalidTime)?;
    let gb_to_bytes = |value: &Value| value.as_u64()?.checked_mul(1 << 30);
    let disk_failed = row["failures"].as_array().is_some_and(|failures| {
        failures.iter().any(|failure| {
            failure.as_str().is_some_and(|detail| {
                detail.starts_with("disk:") || detail.starts_with("disk.mount:")
            })
        })
    });
    let work_free_bytes = if disk_failed {
        None
    } else if let Some(drives) = row["work_drives"]
        .as_array()
        .filter(|drives| !drives.is_empty())
    {
        drives
            .iter()
            .filter_map(|drive| {
                let free = drive["disk_free_gb"].as_u64()?;
                (free >= drive["disk_floor_gb"].as_u64()?)
                    .then(|| gb_to_bytes(&drive["disk_free_gb"]))
                    .flatten()
            })
            .max()
    } else if let Some(mounts) = row["work_mounts"]
        .as_object()
        .filter(|mounts| !mounts.is_empty())
    {
        mounts
            .values()
            .map(gb_to_bytes)
            .collect::<Option<Vec<_>>>()
            .and_then(|sizes| sizes.into_iter().min())
    } else {
        gb_to_bytes(&row["disk_free_gb"])
    };
    let reading = Readiness {
        capabilities: Capabilities {
            checked_at,
            sandbox_ok: row["sandbox_ok"].as_bool(),
            tools_ok: row["tools_ok"].as_bool(),
            tokens_ok: row["tokens_ok"].as_bool(),
            trust_ok: row["trust_ok"].as_bool(),
            keeper_ok: row["keeper_ok"].as_bool(),
            cargo_tools_ok: None,
            python_ok: row["python_ok"].as_bool(),
            run_root_ok: row["run_root_ok"].as_bool(),
            target_dir_ok: row["target_dir_ok"].as_bool(),
        },
        work_free_bytes,
        cargo_free_bytes: row["cargo_build"]["free_bytes"].as_u64(),
    };
    Ok(CheckedReadiness {
        reading,
        checked_at: Duration::new(checked_at, checked.timestamp_subsec_nanos()),
    })
}

/// The local route and sweep parser reject other hosts and preserve the original evidence.
#[cfg(test)]
#[test]
fn local_readiness_uses_the_sweep_verdict_and_disk_fields() {
    use serde_json::json;
    let home = tempfile::tempdir().unwrap();
    let registry = HostRegistry::from_json_str(&json!({"version":1,"self":"FERN-BOX","hosts":[{
        "id":"fern","aliases":["fern-box"],"os":"linux","transport":"local","roles":["implement"],
        "env":{"PG_HOST_ROLES":"keeper"},"state_dir":home.path(),
        "warmup":{"warmup_s":1,"ramp_mb":{"implement":4096}},
        "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
        "session_mb":4096,"repos":{}
    }]}).to_string()).unwrap();
    let host = registry.self_host();
    let dir = home.path().join(".local/state/plangraph/host-ready");
    std::fs::create_dir_all(&dir).unwrap();
    let now = DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap();
    let at = now - chrono::TimeDelta::seconds(130);
    let mut row = json!({"host":"fern","ok":true,"checked_at":at.to_rfc3339(),"sandbox_ok":true,
    "disk_free_gb":300,"cargo_build":{"free_bytes":123},"work_drives":[
        {"disk_free_gb":100,"disk_floor_gb":120},{"disk_free_gb":80,"disk_floor_gb":75}
    ]});
    let write = |row: &Value| std::fs::write(dir.join("fern.json"), row.to_string()).unwrap();
    write(&row);
    let ready = readiness(home.path(), &registry, host).unwrap().reading;
    assert_eq!(ready.capabilities.checked_at, at.timestamp() as u64);
    assert_eq!(ready.capabilities.sandbox_ok, Some(true));
    assert_eq!(ready.work_free_bytes, Some(80 << 30));
    assert_eq!(ready.cargo_free_bytes, Some(123));
    let boundary = at + chrono::TimeDelta::seconds(600);
    assert!(parse_ready(&row, host, boundary).is_ok());
    assert_eq!(
        parse_ready(&row, host, boundary + chrono::TimeDelta::seconds(1)).unwrap_err(),
        HostReadyError::Stale(601)
    );
    row["work_drives"] = Value::Null;
    row["work_mounts"] = json!({"work-a":120,"work-b":90});
    let mounts = parse_ready(&row, host, now).unwrap().reading;
    assert_eq!(mounts.work_free_bytes, Some(90 << 30));
    row["failures"] = json!(["disk: below floor"]);
    let disk_failed = parse_ready(&row, host, now).unwrap().reading;
    assert_eq!(disk_failed.work_free_bytes, None);
    row["ok"] = json!(false);
    row["failures"] = json!(["doctor: failed", "session: stopped"]);
    write(&row);
    assert_eq!(
        readiness(home.path(), &registry, host).unwrap_err(),
        "failed readiness: doctor: failed; session: stopped"
    );
    row["ok"] = Value::Null;
    assert_eq!(
        parse_ready(&row, host, now).unwrap_err(),
        HostReadyError::InvalidVerdict
    );
    row["host"] = json!("juniper");
    write(&row);
    assert_eq!(
        readiness(home.path(), &registry, host).unwrap_err(),
        "local: host-ready identity mismatch; controller: refusing self SSH"
    );
}

/// Keep the diagnostic on the disk field when a valid JSON number exceeds its range.
#[cfg(test)]
#[test]
fn out_of_range_disk_is_a_schema_error() {
    let bytes = br#"{"probe":{"host_id":"fern","os":"linux","mem_total_mb":1,
        "mem_available_mb":1,"swap_total_mb":0,"swap_free_mb":0,"cpus":1,"ts_ms":1000},
        "runs":0,"ready":0,"sessions":[],"top_rss":[],"state_disk_free_bytes":1e400}"#;
    assert_eq!(
        parse_snapshot(bytes).unwrap_err().to_string(),
        "invalid peer snapshot schema at state_disk_free_bytes"
    );
}

/// Fractional readiness must expire between validation and publication in the same second.
#[cfg(test)]
#[test]
fn publisher_refuses_same_second_expiry() {
    use serde_json::json;
    let state = tempfile::tempdir().unwrap();
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"fern","hosts":[{
            "id":"fern","aliases":[],"os":"linux","transport":"local","roles":["implement"],
            "state_dir":state.path(),"warmup":{"warmup_s":1,"ramp_mb":{}},
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "session_mb":1,"repos":{}
        }]})
        .to_string(),
    )
    .unwrap();
    let validated = DateTime::from_timestamp(1600, 50_000_000).unwrap();
    let published = Duration::new(1600, 900_000_000);
    let checked = DateTime::from_timestamp(1000, 100_000_000).unwrap();
    let report =
        json!({"host":"fern","ok":true,"checked_at":checked.to_rfc3339(),"disk_free_gb":2});
    let snapshot = json!({"probe":{"host_id":"fern","os":"linux","mem_total_mb":1,
        "mem_available_mb":1,"swap_total_mb":0,"swap_free_mb":0,"cpus":1,"ts_ms":1600000},
        "runs":0,"ready":0,"sessions":[],"top_rss":[],"state_disk_free_bytes":100});
    super::publish_checked(
        state.path(),
        &registry,
        || published,
        |_| Ok(serde_json::from_value::<Snapshot>(snapshot.clone()).unwrap()),
        |host| parse_ready(&report, host, validated).map_err(|error| error.to_string()),
    )
    .unwrap();
    let request = read_json(&state.path().join("placement-shadow/implement.json")).unwrap();
    let published_host = &request["hosts"][0];
    assert!(
        published_host["state_disk_free_bytes"].is_null(),
        "{request}"
    );
    assert!(published_host["work_free_bytes"].is_null(), "{request}");
}

#[cfg(test)]
#[path = "route_cases.rs"]
mod cases;
