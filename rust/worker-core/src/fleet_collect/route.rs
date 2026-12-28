//! Read published evidence over the same registry SSH/WSL routes used by the spawner.
use super::{has_deploy_role, local::snapshot_path, Observation, Readiness};
use crate::{
    admission::{check_host_ready, Capabilities, HostReadyError},
    host_command,
    hosts::{HostEntry, HostRegistry},
    run::record_file::{read_json, ReadError},
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::{
    io,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const READ_LIMIT: Duration = Duration::from_secs(6);
pub(super) const READY_DIR: &str = ".local/state/plangraph/host-ready";

/// Read one peer's private snapshot. The remote end does no measurement on this request.
pub fn peer(host: &HostEntry) -> io::Result<Observation> {
    let path = snapshot_path(host);
    serde_json::from_slice(&remote_file(host, &path)?).map_err(io::Error::other)
}

/// Use the local readiness report, with a keeper fallback for evidence about peers.
/// Keep the original check time so a new collector pass cannot renew old capabilities.
pub fn readiness(
    home: &Path,
    registry: &HostRegistry,
    host: &HostEntry,
) -> Result<Readiness, String> {
    let relative = format!("{READY_DIR}/{}.json", host.id);
    let local_error = match read_json(&home.join(&relative)) {
        Ok(row) => match parse_ready(&row, host, Utc::now()) {
            Ok(ready) => return Ok(ready),
            Err(error @ HostReadyError::Failed(_)) => return Err(error.to_string()),
            Err(error) => error.to_string(),
        },
        Err(ReadError::Missing) => "missing host-ready report".into(),
        Err(ReadError::Invalid) => "unreadable host-ready report".into(),
    };
    if host.id == registry.self_host().id {
        return Err(local_error);
    }
    let mut keepers = registry
        .hosts
        .iter()
        .filter(|entry| has_deploy_role(entry, "keeper"));
    let Some(keeper) = keepers
        .next()
        .filter(|keeper| keeper.id != registry.self_host().id && keepers.next().is_none())
    else {
        return Err(local_error);
    };
    // Resolve the home in the guest shell. The outer quotes keep the script together
    // when Windows SSH assembles the WSL command line.
    let command = format!("exec cat -- ~/{relative}");
    let bytes = if keeper.wsl_distro.is_some() {
        read_ssh(keeper, &["sh", "-c", &format!("\"{command}\"")])
    } else {
        read_ssh(keeper, &[&command])
    };
    let remote = bytes
        .map_err(|error| error.to_string())
        .and_then(|bytes| {
            serde_json::from_slice(&bytes).map_err(|_| "invalid host-ready JSON".into())
        })
        .and_then(|row| parse_ready(&row, host, Utc::now()).map_err(|error| error.to_string()));
    remote.map_err(|error| format!("local: {local_error}; keeper: {error}"))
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
        read_ssh(host, &["cat", "--", word])
    } else {
        read_ssh(
            host,
            &[&format!("cat -- '{}'", word.replace('\'', "'\\''"))],
        )
    }
}

/// Apply one hard cap including command startup, and accept only the bounded stdout.
fn read_ssh(host: &HostEntry, args: &[&str]) -> io::Result<Vec<u8>> {
    host_command::output_before(
        ssh_command(host)?.args(args),
        READ_LIMIT,
        Some(Instant::now() + READ_LIMIT),
    )
}

/// Prepare the existing registry SSH route, including the WSL guest hop when present.
pub(super) fn ssh_command(host: &HostEntry) -> io::Result<Command> {
    let route = host
        .ssh_route()
        .ok_or_else(|| io::Error::other("no SSH route"))?;
    let mut command = host_command::ssh(&route)?;
    if let Some(distro) = host.wsl_distro.as_deref() {
        command.args(host_command::wsl_exec(distro, None)?);
    }
    Ok(command)
}

/// Retain only readiness fields that the shared chooser actually uses as evidence.
fn parse_ready(
    row: &Value,
    host: &HostEntry,
    now: DateTime<Utc>,
) -> Result<Readiness, HostReadyError> {
    let checked_at = check_host_ready(row, &host.id, now, None)?
        .timestamp()
        .try_into()
        .map_err(|_| HostReadyError::InvalidTime)?;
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
    Ok(Readiness {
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
    let ready = readiness(home.path(), &registry, host).unwrap();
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
    assert_eq!(
        parse_ready(&row, host, now).unwrap().work_free_bytes,
        Some(90 << 30)
    );
    row["failures"] = json!(["disk: below floor"]);
    assert_eq!(parse_ready(&row, host, now).unwrap().work_free_bytes, None);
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
        "host-ready identity mismatch"
    );
}
