//! Read published evidence over the same registry SSH/WSL routes used by the spawner.
use super::{has_deploy_role, local::snapshot_path, Observation, Readiness};
use crate::{
    admission::{self, Capabilities},
    host_command,
    hosts::{HostEntry, HostRegistry},
    run::record_file::read_json,
};
use serde_json::Value;
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

const READ_LIMIT: Duration = Duration::from_secs(6);

/// Read one peer's private snapshot. The remote end does no measurement on this request.
pub fn peer(host: &HostEntry) -> io::Result<Observation> {
    let path = snapshot_path(host);
    serde_json::from_slice(&remote_file(host, &path)?).map_err(io::Error::other)
}

/// Use the readiness timer's existing results, locally or from the registry's keeper.
/// Keep the original check time so a new collector pass cannot renew old capabilities.
pub fn readiness(home: &Path, registry: &HostRegistry, host: &HostEntry) -> Option<Readiness> {
    let relative = format!(".local/state/plangraph/host-ready/{}.json", host.id);
    let local = read_json(&home.join(&relative))
        .ok()
        .and_then(|row| parse_ready(&row, host));
    if local.as_ref().is_some_and(|ready| {
        admission::reading_age(super::now(), ready.capabilities.checked_at).is_ok()
    }) {
        return local;
    }
    let mut keepers = registry
        .hosts
        .iter()
        .filter(|entry| has_deploy_role(entry, "keeper"));
    let remote = keepers
        .next()
        .filter(|keeper| keeper.id != registry.self_host && keepers.next().is_none())
        .and_then(|keeper| {
            // The host-ready producer always writes under the account home. For a WSL keeper
            // the registry's state directory supplies the usual guest absolute path.
            let bytes = if keeper.wsl_distro.is_some() {
                remote_file(
                    keeper,
                    &Path::new(&keeper.state_dir)
                        .join("host-ready")
                        .join(format!("{}.json", host.id)),
                )
            } else {
                read_ssh(keeper, &[&format!("cat -- \"$HOME\"/{relative}")])
            }
            .ok()?;
            parse_ready(&serde_json::from_slice(&bytes).ok()?, host)
        });
    remote.or(local)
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
    let route = host
        .ssh_route()
        .ok_or_else(|| io::Error::other("no SSH route"))?;
    let mut command = host_command::ssh(&route)?;
    if let Some(distro) = host.wsl_distro.as_deref() {
        command.args(host_command::wsl_exec(distro, None)?);
    }
    host_command::output_before(
        command.args(args),
        READ_LIMIT,
        Some(Instant::now() + READ_LIMIT),
    )
}

/// Retain only readiness fields that the shared chooser actually uses as evidence.
fn parse_ready(row: &Value, host: &HostEntry) -> Option<Readiness> {
    if row["host"] != host.id || row["reachable"] != true {
        return None;
    }
    let checked_at = chrono::DateTime::parse_from_rfc3339(row["checked_at"].as_str()?)
        .ok()?
        .timestamp()
        .try_into()
        .ok()?;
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
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .min()
    } else {
        gb_to_bytes(&row["disk_free_gb"])
    };
    Some(Readiness {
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
