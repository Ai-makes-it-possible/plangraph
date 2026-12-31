//! Hand the readiness sweep's reports to every worker over the sweep's own SSH routes.
//!
//! A worker's feeder and fleet collector read their host's report from the worker's own
//! state directory. The sweep runs on the keeper only, so this step copies each report
//! verbatim (its `checked_at` stays the time of measurement, so the reader's age check
//! stays true) and replaces the remote file atomically.
use crate::{
    fleet_collect::workers,
    host_command,
    hosts::{HostEntry, HostRegistry},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{io, path::Path, process::Command, time::Duration};

const PUSH_LIMIT: Duration = Duration::from_secs(15);
const REMOTE_DIR: &str = "$HOME/.local/state/plangraph/host-ready";

/// One host's outcome: how many reports it received, or why none did.
pub type Outcome = (String, io::Result<usize>);

/// The complete set of reports the sweep holds, one `<id>.json` per registry worker.
/// A missing or non-JSON report is left out; the reader treats its absence as missing.
fn reports(dir: &Path, registry: &HostRegistry) -> Vec<(String, Vec<u8>)> {
    workers(registry)
        .filter(|host| {
            !host.id.is_empty()
                && host
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
        .filter_map(|host| {
            let bytes = std::fs::read(dir.join(format!("{}.json", host.id))).ok()?;
            serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .filter(serde_json::Value::is_object)?;
            Some((format!("{}.json", host.id), bytes))
        })
        .collect()
}

/// The set plus, for a host the sweep names by its id but that knows itself by an alias, its own
/// report again under that alias: the reader needs the file name and the `host` field to carry
/// the worker's own name. The time of measurement is untouched.
fn with_alias_copies(set: &[(String, Vec<u8>)], host: &HostEntry) -> Vec<(String, Vec<u8>)> {
    let mut all = set.to_vec();
    let own = set
        .iter()
        .find(|(name, _)| *name == format!("{}.json", host.id));
    for alias in &host.aliases {
        let valid = !alias.is_empty()
            && alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
        let name = format!("{alias}.json");
        if !valid || all.iter().any(|(taken, _)| *taken == name) {
            continue;
        }
        let renamed = own
            .and_then(|(_, bytes)| serde_json::from_slice::<serde_json::Value>(bytes).ok())
            .filter(serde_json::Value::is_object)
            .map(|mut row| {
                row["host"] = alias.as_str().into();
                row.to_string().into_bytes()
            });
        all.extend(renamed.map(|bytes| (name, bytes)));
    }
    all
}

/// Give every worker but this one the whole set. A failing host never stops the others.
pub fn push(
    dir: &Path,
    registry: &HostRegistry,
    put: impl Fn(&HostEntry, &[(String, Vec<u8>)]) -> io::Result<()>,
) -> Vec<Outcome> {
    let set = reports(dir, registry);
    let local = registry.self_host().id.clone();
    workers(registry)
        .filter(|host| host.id != local)
        .map(|host| {
            let set = with_alias_copies(&set, host);
            let result = if set.is_empty() {
                Err(io::Error::other("no readiness report to hand over"))
            } else {
                // A Windows SSH command line is short; a WSL host takes one report per call.
                let size = if host.wsl_distro.is_some() {
                    1
                } else {
                    set.len()
                };
                let count = set.len();
                set.chunks(size)
                    .try_for_each(|part| put(host, part))
                    .map(|()| count)
            };
            (host.id.clone(), result)
        })
        .collect()
}

/// The remote step: write each report beside its name, then rename it into place.
fn remote_script(part: &[(String, Vec<u8>)]) -> String {
    // No double quote: a WSL route wraps the whole script in one.
    let mut script = format!("umask 077; d={REMOTE_DIR}; mkdir -p $d");
    for (name, bytes) in part {
        script.push_str(&format!(
            " && printf %s {} | base64 -d > $d/.{name}.tmp && mv -f $d/.{name}.tmp $d/{name}",
            STANDARD.encode(bytes)
        ));
    }
    script
}

/// The SSH command that writes the reports on one host through its registry SSH or WSL route.
fn put_command(host: &HostEntry, part: &[(String, Vec<u8>)]) -> io::Result<Command> {
    let route = host
        .ssh_route()
        .ok_or_else(|| io::Error::other("no SSH route"))?;
    let mut command = host_command::ssh(&route)?;
    let script = remote_script(part);
    if let Some(distro) = host.wsl_distro.as_deref() {
        command.args(host_command::wsl_exec(distro, None)?);
        command.args(["sh", "-c", &format!("\"{script}\"")]);
    } else {
        command.arg(script);
    }
    Ok(command)
}

/// Write the reports to one host; a failure carries the first line of the remote's complaint.
pub fn ssh_put(host: &HostEntry, part: &[(String, Vec<u8>)]) -> io::Result<()> {
    let output = host_command::capture(&mut put_command(host, part)?, PUSH_LIMIT)?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let line: String = stderr
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(200)
        .collect();
    Err(io::Error::other(format!(
        "remote write exited {}: {line}",
        output.status
    )))
}

#[cfg(test)]
mod tests;
