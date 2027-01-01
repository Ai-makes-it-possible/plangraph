//! Read published snapshots and readiness over the registry's SSH and WSL routes.
#[path = "route_identity.rs"]
mod identity;

use super::{
    has_deploy_role, local::snapshot_path, CheckedReadiness, Observation, Readiness, Snapshot,
};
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
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const SNAPSHOT_LIMIT: Duration = Duration::from_secs(5);
const CONTROLLER_LIMIT: Duration = Duration::from_secs(5);
const REMOTE_TIMEOUT: &str = "/usr/bin/timeout --signal=KILL 4s";
// The POSIX shell reports a numeric status to SSH even if timeout killed its own process.
const POSIX_EXIT: &str = "; exit $?";
const CONTROLLER: &str = "PG_FLEET_READY_CONTROLLER";

/// Read one peer's timer-published snapshot through the existing transport.
pub fn peer(host: &HostEntry) -> io::Result<Snapshot> {
    parse_snapshot(&remote_file(host, &snapshot_path(host))?)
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
    readiness_with(home, registry, host, Utc::now, read_controller, machine_id)
}

/// Resolve and validate existing evidence at the time each report finishes reading.
fn readiness_with(
    home: &Path,
    registry: &HostRegistry,
    host: &HostEntry,
    clock: impl Fn() -> DateTime<Utc>,
    read_controller: impl FnOnce(&HostEntry, &str) -> io::Result<Vec<u8>>,
    machine_id: impl Fn(Option<&HostEntry>) -> io::Result<String>,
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
        prove_distinct(registry, controller, machine_id)?;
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
    validate_controller_route(registry, selected).map_err(|error| error.to_string())?;
    Ok(selected)
}

/// Require a distinct controller with a supported SSH transport.
fn validate_controller_route(registry: &HostRegistry, host: &HostEntry) -> io::Result<()> {
    if host.id == registry.self_host().id {
        return Err(io::Error::other("refusing self SSH"));
    }
    if host.os != Os::Linux {
        return Err(io::Error::other("no POSIX or WSL guest route"));
    }
    let route = host
        .ssh_route()
        .ok_or_else(|| io::Error::other("no SSH route"))?;
    if identity::is_self_route(registry, host, &route) {
        return Err(io::Error::other("refusing self SSH"));
    }
    ssh_command(&route, host.wsl_distro.as_deref()).map(drop)
}

/// A route that only shares a short label with this host must reach another machine.
/// Refuse when both machine identities are equal, or when either cannot be read.
fn prove_distinct(
    registry: &HostRegistry,
    controller: &HostEntry,
    machine_id: impl Fn(Option<&HostEntry>) -> io::Result<String>,
) -> Result<(), String> {
    let ambiguous = controller.ssh_route().is_some_and(|route| {
        identity::classify(registry, controller, &route) == identity::Route::Ambiguous
    });
    if !ambiguous {
        return Ok(());
    }
    let local = machine_id(None)
        .map_err(|err| format!("controller identity unproven: local machine id: {err}"))?;
    let remote = machine_id(Some(controller))
        .map_err(|err| format!("controller identity unproven: controller machine id: {err}"))?;
    if local.eq_ignore_ascii_case(&remote) {
        return Err("refusing self SSH".into());
    }
    Ok(())
}

/// Read the stable machine identity of this computer or of an SSH or WSL controller.
fn machine_id(controller: Option<&HostEntry>) -> io::Result<String> {
    let path = Path::new("/etc/machine-id");
    let bytes = match controller {
        None => std::fs::read(path)?,
        Some(host) => remote_file(host, path)?,
    };
    let id = String::from_utf8_lossy(&bytes).trim().to_owned();
    if id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid machine id",
        ))
    }
}

/// Read only the canonical report in the controller's home, with a destination process cap.
fn read_controller(host: &HostEntry, relative: &str) -> io::Result<Vec<u8>> {
    // The canonical ID is validated before interpolation. The guest command contains
    // no Windows-shell substitutions, including when PowerShell is the default shell.
    let request = format!("{REMOTE_TIMEOUT} cat -- ~/{relative}");
    if host.wsl_distro.is_some() {
        read_ssh(
            host,
            &["sh", "-c", &format!("\"exec {request}\"")],
            CONTROLLER_LIMIT,
        )
    } else {
        read_ssh(host, &[&format!("{request}{POSIX_EXIT}")], CONTROLLER_LIMIT)
    }
}

/// Read an absolute footprint path through either a POSIX shell or the WSL launcher.
fn remote_file(host: &HostEntry, path: &Path) -> io::Result<Vec<u8>> {
    let word = path
        .to_str()
        .filter(|word| word.starts_with('/'))
        .ok_or_else(|| io::Error::other("invalid peer snapshot path"))?;
    if host.wsl_distro.is_some() {
        if !word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/._+-".contains(&byte))
        {
            return Err(io::Error::other("invalid WSL snapshot path"));
        }
        read_ssh(
            host,
            &["/usr/bin/timeout", "--signal=KILL", "4s", "cat", "--", word],
            SNAPSHOT_LIMIT,
        )
    } else {
        read_ssh(
            host,
            &[&format!(
                "{REMOTE_TIMEOUT} cat -- '{}'{POSIX_EXIT}",
                word.replace('\'', "'\\''")
            )],
            SNAPSHOT_LIMIT,
        )
    }
}

/// Apply one hard cap including command startup, and accept only the bounded stdout.
fn read_ssh(host: &HostEntry, args: &[&str], limit: Duration) -> io::Result<Vec<u8>> {
    let route = host
        .ssh_route()
        .ok_or_else(|| io::Error::other("no SSH route"))?;
    let mut command = ssh_command(&route, host.wsl_distro.as_deref())?;
    host_command::output_before_remote_timeout(command.args(args), limit, Instant::now() + limit)
}

/// Assemble the registry's existing POSIX or WSL SSH transport.
fn ssh_command(route: &str, distro: Option<&str>) -> io::Result<Command> {
    let mut command = host_command::ssh(route)?;
    if let Some(distro) = distro {
        command.args(host_command::wsl_exec(distro, None)?);
    }
    Ok(command)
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

#[cfg(test)]
#[path = "route_cases.rs"]
mod cases;
