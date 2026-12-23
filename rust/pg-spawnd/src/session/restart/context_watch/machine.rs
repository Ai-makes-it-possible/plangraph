//! The pass on a real computer: other computers over SSH, transcripts, the card checker and
//! the two inboxes.

use super::{HostView, WatchHost};
use crate::session::{
    paths::{shell_quote, var},
    placement::name_is_local,
    process,
    restart::{
        cli::Machine,
        lifecycle::{Ctx, Host},
    },
};
use chrono::{DateTime, Utc};
use pg_worker_core::{host_command, host_policy_copy::FILENAME};
use serde_json::{json, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime},
};

/// The longest one other computer may delay the pass.
const LIST_TIMEOUT: Duration = Duration::from_secs(20);
const LIST_COMMAND: &str = "claude agents --json --all";

/// Whether every element is a session row: one that names a session and says whether it runs
/// (`status` for an interactive session, `state` for a background one). A list with anything
/// else is no session list: a row that cannot be judged would pass for a dead session.
pub(in crate::session::restart) fn session_rows(rows: &[Value]) -> bool {
    let says = |row: &Value, keys: &[&str]| {
        keys.iter()
            .any(|key| row[*key].as_str().is_some_and(|s| !s.is_empty()))
    };
    rows.iter()
        .all(|row| says(row, &["sessionId", "id", "name"]) && says(row, &["status", "state"]))
}

/// The worker map of the daemon roster, refused when the file exists but is not one or a worker
/// names no process. No file means no daemon and no workers.
pub(in crate::session::restart) fn check_daemon_roster(path: &Path) -> io::Result<Value> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(error) => {
            return Err(io::Error::other(format!(
                "daemon roster unreadable: {error}"
            )))
        }
    };
    let named = |worker: &Value| worker["pid"].as_i64().is_some_and(|pid| pid > 0);
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .map(|mut doc| doc["workers"].take())
        .filter(|workers| {
            workers
                .as_object()
                .is_some_and(|all| all.values().all(named))
        })
        .ok_or_else(|| io::Error::other("daemon roster malformed"))
}

/// Ask one computer for its sessions. SSH's own failure and silence are "unreachable";
/// every other answer without a session list is "unverifiable". Err is a fault of this
/// computer: SSH could not be run here, which says nothing about the other one.
fn list(destination: &str) -> Result<HostView, String> {
    let fault = |error: &dyn std::fmt::Display| format!("ssh could not be run here: {error}");
    let mut command = host_command::ssh(destination).map_err(|error| fault(&error))?;
    command.arg(format!("bash -lc {}", shell_quote(LIST_COMMAND)));
    Ok(match process::capture(&mut command, None, LIST_TIMEOUT) {
        Ok(out) if out.status.success() => serde_json::from_slice::<Vec<Value>>(&out.stdout)
            .ok()
            .filter(|rows| session_rows(rows))
            .map_or_else(
                || HostView::Unverifiable("no session list in the answer".into()),
                HostView::Rows,
            ),
        Ok(out) if out.status.code() == Some(255) => HostView::Unreachable("ssh failed".into()),
        Ok(out) => HostView::Unverifiable(format!("session list command: {}", out.status)),
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            HostView::Unreachable("no answer in time".into())
        }
        Err(error) => return Err(fault(&error)),
    })
}

impl Machine {
    /// The newest transcript of a session: a worktree switch moves it between project folders.
    fn transcript(&self, session_id: &str) -> Option<(SystemTime, PathBuf)> {
        if session_id.is_empty()
            || !session_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return None;
        }
        fs::read_dir(self.config.join("projects"))
            .ok()?
            .flatten()
            .filter_map(|project| {
                let path = project.path().join(format!("{session_id}.jsonl"));
                let info = fs::symlink_metadata(&path).ok().filter(|m| m.is_file())?;
                Some((info.modified().ok()?, path))
            })
            .max()
    }
}

impl WatchHost for Machine {
    /// The sessions of every enabled host of the launch policy, each read on its own.
    fn other_hosts(&self) -> Result<Vec<(String, HostView)>, String> {
        let policy = crate::host_policy::load(Some(&self.ops.join(FILENAME)))?;
        let local = &self.local;
        // A host without an SSH route stays in the list as unknown: left out, a role last seen
        // there would count as absent.
        let others = crate::host_policy::hosts(policy.as_ref())
            .filter(|row| row["enabled"].as_bool().unwrap_or(true))
            .filter_map(|row| {
                let name = row["name"].as_str()?;
                let ssh = row["ssh"].as_str().filter(|s| !s.is_empty());
                (!name_is_local(local, name)).then(|| (name.to_owned(), ssh.map(str::to_owned)))
            });
        let mut asked = Vec::new();
        for (name, ssh) in others {
            let reader = ssh
                .map(|ssh| thread::Builder::new().spawn(move || list(&ssh)))
                .transpose()
                .map_err(|error| format!("no thread to ask {name}: {error}"))?;
            asked.push((name, reader));
        }
        asked
            .into_iter()
            .map(|(name, reader)| {
                let view = match reader {
                    Some(reader) => reader.join().map_err(|_| "a host reader failed")??,
                    None => HostView::Unverifiable("no SSH route in the launch policy".into()),
                };
                Ok((name, view))
            })
            .collect()
    }

    /// The context fill its transcript shows.
    fn context_tokens(&self, session_id: &str) -> Option<u64> {
        let (_, path) = self.transcript(session_id)?;
        crate::context_usage::transcript_fill(&path).and_then(|n| u64::try_from(n).ok())
    }

    /// Seconds since the transcript was last written.
    fn idle_s(&self, session_id: &str) -> Option<f64> {
        let (modified, _) = self.transcript(session_id)?;
        Some(modified.elapsed().map_or(0.0, |d| d.as_secs_f64()))
    }

    /// What the handoff check says against a card.
    fn card_problem(&self, card: &Path) -> Option<String> {
        let argv = ["handoff-check".to_owned(), card.display().to_string()];
        match self.run(&argv) {
            Ok((0, _)) => None,
            Ok((code, out)) => Some(
                out.lines()
                    .find(|line| !line.trim().is_empty())
                    .map_or_else(|| format!("handoff-check exit {code}"), str::to_owned),
            ),
            // A checker that cannot run refuses: an unchecked card is never restarted from.
            Err(error) => Some(format!("handoff-check unavailable: {error}")),
        }
    }

    /// Append one line to the inbox of the role.
    fn tell_session(&self, role: &str, session_id: &str, line: &str) -> io::Result<()> {
        let home = std::env::home_dir().unwrap_or_default();
        // Where the inbox's reader looks.
        let base =
            var("FLEET_STATE_DIR").map_or_else(|| home.join(".local/state/fleet"), PathBuf::from);
        let role = if role.is_empty() { session_id } else { role };
        if !crate::session::paths::basename(role) {
            return Err(io::Error::other("role is not a file name"));
        }
        let path = base.join("inbox").join(format!("{role}.jsonl"));
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let at = DateTime::<Utc>::from(SystemTime::now()).format("%Y-%m-%dT%H:%MZ");
        let entry = json!({"ts": at.to_string(), "from": "ctx-watchdog", "session_id": session_id,
            "turn": 0, "status": "refused", "line": line});
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        io::Write::write_all(&mut file, format!("{entry}\n").as_bytes())
    }

    /// Put one line into the router's inbox.
    fn deliver(&self, line: &str) -> bool {
        self.stored_alert(line)
    }
}

/// Run one pass on this computer and print its decisions.
pub(in crate::session::restart) fn main(
    machine: &Machine,
    ctx: &Ctx,
    args: &[String],
    roles: Result<Vec<String>, String>,
) -> i32 {
    let mut opts = super::Opts::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--apply" => opts.apply = true,
            "--only-session" => match rest.next() {
                Some(id) => opts.only_session = Some(id.clone()),
                None => {
                    eprintln!("context-watchdog: --only-session requires a session id");
                    return 2;
                }
            },
            _ => {
                eprintln!(
                    "usage: session-lifecycle context-watchdog [--apply] [--only-session ID]"
                );
                return 2;
            }
        }
    }
    let roles = match roles {
        Ok(roles) => roles,
        Err(error) => {
            // A dry run tells nobody.
            if opts.apply {
                machine.alert(&error);
            } else {
                eprintln!("context-watchdog: {error}");
            }
            return 1;
        }
    };
    let home = std::env::home_dir().unwrap_or_default();
    let policy_path = machine.ops.join(FILENAME);
    let watch = super::Watch {
        ctx,
        guard: super::super::card::guard_dir(&home),
        router: machine.ops.parent().map(Path::to_owned).unwrap_or_default(),
        policy: crate::session::policy::load(&policy_path),
        roles,
    };
    let started = machine.now();
    loop {
        let pass_start = SystemTime::now();
        let report = super::pass(machine, &watch, &opts);
        for line in &report.lines {
            println!("{line}");
        }
        // A ready marker written during the pass gets a fresh one, not the next timer beat.
        let again = opts.apply
            && opts.only_session.is_none()
            && report.code == 0
            && ready_since(&watch.guard, pass_start);
        if !again || machine.now() - started >= 300.0 {
            return report.code;
        }
    }
}

/// Whether a ready marker was written after `start`.
fn ready_since(guard: &Path, start: SystemTime) -> bool {
    fs::read_dir(guard).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry.file_name().to_string_lossy().ends_with(".ready.json")
                && entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|at| at >= start)
        })
    })
}
