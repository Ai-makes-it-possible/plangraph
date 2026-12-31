//! Private, per-handover inputs for the digest run by the actual successor session.

use super::super::{
    lifecycle::{exit_verified, Host, ReadyProcess},
    prompt,
};
use crate::{
    record_file::{open_record, read_json},
    session::{
        paths::{shell_quote, var},
        process,
    },
};
use serde_json::{json, Value};
use std::{
    fs, io,
    io::Read,
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const BINDING: &str = "digest.json";
const PATHS: &str = "digest.paths";
const EXIT: &str = "digest.exit";
const STOPPED: &str = "digest.stopped";
const LOCATIONS: [&str; 3] = [
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_DAEMON_ROSTER",
    "PLANGRAPH_PROC_ROOT",
];

fn sidecar(card: &Path, name: &str) -> PathBuf {
    card.with_file_name(name)
}

/// Save the launcher locations needed by the daemon's environment-independent digest.
pub(in crate::session::restart) fn stage(
    role: &str,
    predecessor: &str,
    card: &Path,
    config: &Path,
) -> std::io::Result<()> {
    let (binding, pair) = binding(role, predecessor, card)?;
    let config = std::path::absolute(config)?;
    let roster = var("CLAUDE_DAEMON_ROSTER")
        .map_or_else(|| config.join("daemon/roster.json"), PathBuf::from);
    let proc_root = var("PLANGRAPH_PROC_ROOT").unwrap_or_else(|| "/proc".into());
    let paths = [
        config,
        std::path::absolute(roster)?,
        std::path::absolute(proc_root)?,
    ];
    prompt::publish(&sidecar(&binding, PATHS), &json!(paths).to_string())?;
    prompt::publish(&binding, &pair.to_string())
}

/// The exact pair supplied in the startup command and matched against the private record.
fn binding(role: &str, predecessor: &str, card: &Path) -> io::Result<(PathBuf, Value)> {
    if !crate::session::request::valid_id(predecessor) {
        return Err(std::io::Error::other("invalid ready digest predecessor"));
    }
    let card = std::path::absolute(card)?;
    let input = json!([role, predecessor, card]);
    Ok((sidecar(&card, BINDING), input))
}

/// Enable later exit checks only after the successor has taken ownership.
pub(in crate::session::restart) fn record_retirement(
    card: &Path,
    predecessor: &str,
    process: &ReadyProcess,
) -> io::Result<()> {
    prompt::publish(
        &sidecar(card, EXIT),
        &json!([predecessor, process]).to_string(),
    )
}

/// Write the receipt the successor requires before acting on carried orders.
pub(in crate::session::restart) fn record_stop(
    card: &Path,
    predecessor: &str,
) -> std::io::Result<()> {
    prompt::publish(&sidecar(card, STOPPED), predecessor)
}

struct Input {
    predecessor: String,
    card: PathBuf,
    paths: [PathBuf; 3],
}

impl Input {
    /// Bind the startup command and launcher locations to the same private directory.
    fn read(role: &str) -> Option<Self> {
        let path = PathBuf::from(var("PLANGRAPH_READY_DIGEST_FILE")?);
        let directory = path.parent()?;
        if !path.is_absolute()
            || path.file_name()?.to_str()? != BINDING
            || !directory
                .file_name()?
                .to_str()?
                .starts_with(super::FROZEN_PREFIX)
            || directory.parent()?.file_name()?.to_str()? != "launch"
            || !fs::symlink_metadata(directory)
                .is_ok_and(|info| info.is_dir() && info.mode() & 0o077 == 0)
        {
            return None;
        }
        let supplied: Value = serde_json::from_str(&var("PLANGRAPH_READY_DIGEST")?).ok()?;
        if read_json(&path).ok()? != supplied {
            return None;
        }
        let (bound_role, predecessor, card): (String, String, PathBuf) =
            serde_json::from_value(supplied).ok()?;
        if bound_role != role
            || card.parent() != Some(directory)
            || !crate::session::request::valid_id(&predecessor)
        {
            return None;
        }
        let paths: [PathBuf; 3] =
            serde_json::from_value(read_json(&sidecar(&card, PATHS)).ok()?).ok()?;
        paths.iter().all(|path| path.is_absolute()).then_some(Self {
            predecessor,
            card,
            paths,
        })
    }

    /// Use the launcher's paths for the digest and its verifier even under an existing daemon.
    fn environment(&self) -> impl Iterator<Item = (&'static str, &Path)> {
        LOCATIONS
            .into_iter()
            .zip(self.paths.iter().map(PathBuf::as_path))
    }

    /// Reconcile a delayed exit only while a final receipt is missing.
    fn run(&self, role: &str) -> io::Error {
        let mut receipt = String::new();
        let stopped = open_record(&sidecar(&self.card, STOPPED)).is_ok_and(|file| {
            file.take(37).read_to_string(&mut receipt).is_ok() && receipt == self.predecessor
        });
        if !stopped && sidecar(&self.card, EXIT).is_file() {
            if let Ok(exe) = std::env::current_exe() {
                let _ = process::capture(
                    Command::new(exe)
                        .args(["session-lifecycle", "ready-digest-stop", role])
                        .envs(self.environment()),
                    None,
                    Duration::from_secs(8),
                );
            }
        }
        Command::new("plangraph")
            .args(["resume-digest", "--role", role])
            .envs(self.environment())
            .exec()
    }

    /// Give a bound digest one fresh exit check without issuing another stop.
    fn recheck(&self, host: &dyn Host) -> Option<()> {
        if !self
            .environment()
            .all(|(key, path)| std::env::var_os(key).as_deref() == Some(path.as_os_str()))
        {
            return None;
        }
        let (id, process): (String, ReadyProcess) =
            serde_json::from_value(read_json(&sidecar(&self.card, EXIT)).ok()?).ok()?;
        if id != self.predecessor
            || !matches!(&process, ReadyProcess::Verified { pid, start } if *pid > 0 && !start.is_empty())
            || !exit_verified(host, &id, &process).ok()?
        {
            return None;
        }
        record_stop(&self.card, &id).ok()
    }
}

/// Dispatch the startup adapter and its single-sample exit verifier.
pub(in crate::session::restart) fn command(host: &dyn Host, args: &[String]) -> i32 {
    let [action, role] = args else { return 2 };
    let Some(input) = Input::read(role) else {
        eprintln!("ready digest binding unavailable; run the same command again");
        return 2;
    };
    if action == "ready-digest-stop" {
        return i32::from(input.recheck(host).is_none());
    }
    let error = input.run(role);
    eprintln!("ready digest: cannot run plangraph resume-digest: {error}");
    2
}

/// Render the startup command with a binding that survives daemon environment replacement.
pub(in crate::session::restart) fn directive(
    role: &str,
    predecessor: &str,
    handoff: &Path,
    card: &Path,
) -> Result<String, String> {
    let (binding, pair) = binding(role, predecessor, card)
        .map_err(|error| format!("ready digest binding path unavailable: {error}"))?;
    let input = pair.to_string();
    let exe = std::env::current_exe()
        .map_err(|error| format!("ready digest launcher unavailable: {error}"))?;
    let quote = |path: &Path| {
        path.to_str()
            .filter(|path| !path.contains(['`', '\n', '\r']) && !input.contains('`'))
            .map(shell_quote)
            .ok_or("ready digest binding path cannot be quoted")
    };
    Ok(format!(
        "Restart from handoff {}. Run `PLANGRAPH_READY_DIGEST_FILE={} PLANGRAPH_READY_DIGEST={} {} session-lifecycle ready-digest {}` first. \
         A preview is incomplete. Give a brief startup response, then run the same command again \
         until it confirms the predecessor has stopped, before acting on carried orders.\n",
        handoff.display(), quote(&binding)?, shell_quote(&input), quote(&exe)?, shell_quote(role)
    ))
}
