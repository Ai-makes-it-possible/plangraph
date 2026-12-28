//! Transfer completed keeper readiness reports through the existing fleet SSH route.
use super::route::{ssh_command, READY_DIR};
use crate::{
    admission::host_ready_time,
    host_command,
    hosts::{valid_id, HostEntry, HostRegistry},
    lockfile::lock_private,
    run::{
        record_file::{read_bytes, read_json, ReadError, MAX_RECORD_BYTES},
        record_io::{atomic_write_private_in_existing_dir, ensure_private_dir},
    },
};
use serde_json::Value;
use std::{
    io::{self, Read, Seek, Write},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

const TRANSFER_TIMEOUT: Duration = Duration::from_secs(8);
const RECEIVE_COMMAND: &str =
    "umask 077; exec ~/.local/bin/pg-fleet-series deliver-readiness --receive";

/// Deliver the reports from this sweep, preserving the sweep's verdict as the exit status.
pub fn deliver_readiness(home: &Path, registry: &HostRegistry, sweep: &Path) -> io::Result<()> {
    let bytes = read_bytes(sweep).map_err(|error| io::Error::other(format!("sweep: {error:?}")))?;
    let reports: Vec<Value> = serde_json::from_slice(&bytes)?;
    if reports.is_empty() {
        return Err(io::Error::other("readiness sweep contained no reports"));
    }
    let mut failed = false;
    std::thread::scope(|scope| {
        for report in &reports {
            let Some((id, ok)) = report["host"]
                .as_str()
                .filter(|id| valid_id(id))
                .zip(report["ok"].as_bool())
            else {
                failed = true;
                eprintln!("HOST-READY-DELIVERY-FAILED invalid sweep report");
                continue;
            };
            failed |= !ok;
            let Some(host) = registry.hosts.iter().find(|host| host.id == id) else {
                eprintln!("HOST-READY-DELIVERY-FAILED {id} host no longer in registry");
                continue;
            };
            if host.id == registry.self_host().id {
                continue;
            }
            scope.spawn(move || match deliver_one(home, host, report) {
                Ok(()) => println!("HOST-READY-DELIVERY-OK {id}"),
                Err(error) => eprintln!("HOST-READY-DELIVERY-FAILED {id} {error}"),
            });
        }
    });
    if failed {
        return Err(io::Error::other("readiness sweep reported a failed host"));
    }
    Ok(())
}

/// Send only the authoritative bytes, and only when they match this sweep's finished report.
fn deliver_one(home: &Path, host: &HostEntry, report: &Value) -> io::Result<()> {
    let path = home.join(READY_DIR).join(format!("{}.json", host.id));
    let bytes = read_bytes(&path)
        .map_err(|error| io::Error::other(format!("controller report: {error:?}")))?;
    if serde_json::from_slice::<Value>(&bytes)? != *report {
        return Err(io::Error::other("controller report differs from the sweep"));
    }
    let mut input = tempfile::tempfile()?;
    input.write_all(&bytes)?;
    input.rewind()?;
    let mut command = ssh_command(host)?;
    if host.wsl_distro.is_some() {
        command.args(["sh", "-c", &format!("\"{RECEIVE_COMMAND}\"")]);
    } else {
        command.arg(RECEIVE_COMMAND);
    }
    host_command::child_stdin(&mut command, Some(Stdio::from(input)));
    let outcome =
        host_command::capture_with_stdin(&mut command, Instant::now() + TRANSFER_TIMEOUT)?;
    if !outcome.status.success() {
        return Err(io::Error::other(format!(
            "remote delivery exited {}",
            outcome.status
        )));
    }
    Ok(())
}

/// Publish only this host's report, serializing the time comparison with the atomic replacement.
pub fn receive_readiness(home: &Path, local: &HostEntry, input: impl Read) -> io::Result<()> {
    let mut bytes = Vec::new();
    input.take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(io::Error::other("readiness report exceeds size limit"));
    }
    let report: Value = serde_json::from_slice(&bytes)?;
    let checked_at =
        host_ready_time(&report, &local.id).map_err(|error| io::Error::other(error.to_string()))?;
    if !report["ok"].is_boolean() {
        return Err(io::Error::other("invalid host-ready verdict"));
    }
    let dir = home.join(READY_DIR);
    ensure_private_dir(&dir)?;
    let _guard = lock_private(&dir.join("delivery.lock"), Duration::from_secs(2))
        .map_err(io::Error::other)?;
    let path = dir.join(format!("{}.json", local.id));
    match read_json(&path) {
        Ok(current) => {
            if host_ready_time(&current, &local.id).is_ok_and(|at| at >= checked_at) {
                return Ok(());
            }
        }
        Err(ReadError::Missing) => {}
        Err(ReadError::Invalid) => return Err(io::Error::other("cannot read existing readiness")),
    }
    atomic_write_private_in_existing_dir(&path, &bytes)
}
