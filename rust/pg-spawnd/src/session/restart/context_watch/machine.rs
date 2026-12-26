//! The pass on a real computer: other computers over SSH, transcripts and the router's inbox.

use super::{
    daemon::{self, Daemon, LIST_COMMAND},
    Background, HostView, WatchHost,
};
use crate::session::{
    paths::{shell_quote, var},
    placement::name_is_local,
    process,
    restart::{
        cli::{process_start, Machine},
        lifecycle::{row_is_live, Ctx, Host},
        successor::{self, Outcome},
    },
};
use pg_worker_core::{host_command, host_policy_copy::FILENAME};
use serde_json::Value;
use std::{
    cell::RefCell,
    fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime},
};

/// The longest one other computer may delay the pass.
const LIST_TIMEOUT: Duration = Duration::from_secs(20);

/// Whether every element is a session row: one that names a session and says whether it runs
/// (`status` for an interactive session, `state` for a background one). A list with anything
/// else is no session list: a row that cannot be judged would pass for a dead session.
pub(super) fn session_rows(rows: &[Value]) -> bool {
    let says = |row: &Value, keys: &[&str]| {
        keys.iter()
            .any(|key| row[*key].as_str().is_some_and(|s| !s.is_empty()))
    };
    rows.iter()
        .all(|row| says(row, &["sessionId", "id", "name"]) && says(row, &["status", "state"]))
}

/// The worker map of the daemon roster, refused when the file exists but is not one or a worker
/// names no process. No file means no daemon and no workers.
pub(super) fn check_daemon_roster(path: &Path) -> io::Result<Value> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(error) => {
            return Err(io::Error::other(format!(
                "daemon roster unreadable: {error}"
            )))
        }
    };
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .map(|mut doc| doc["workers"].take())
        .filter(names_processes)
        .ok_or_else(|| io::Error::other("daemon roster malformed"))
}

/// Whether a roster's `workers` is a table in which every worker names its process.
pub(super) fn names_processes(workers: &Value) -> bool {
    let named = |worker: &Value| worker["pid"].as_i64().is_some_and(|pid| pid > 0);
    workers
        .as_object()
        .is_some_and(|all| all.values().all(named))
}

/// Ask one computer for its sessions. SSH's own failure and silence are "unreachable";
/// every other answer without a session list is "unverifiable". Err is a fault of this
/// computer: SSH could not be run here, which says nothing about the other one.
fn list(destination: &str) -> Result<HostView, String> {
    let fault = |error: &dyn std::fmt::Display| format!("ssh could not be run here: {error}");
    let mut command = host_command::ssh(destination).map_err(|error| fault(&error))?;
    command.arg(format!("bash -lc {}", shell_quote(LIST_COMMAND)));
    Ok(match process::capture(&mut command, None, LIST_TIMEOUT) {
        Ok(out) if out.status.success() => daemon::answer(&out.stdout),
        Ok(out) if out.status.code() == Some(255) => HostView::Unreachable("ssh failed".into()),
        Ok(out) => HostView::Unverifiable(format!("session list command: {}", out.status)),
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            HostView::Unreachable("no answer in time".into())
        }
        Err(error) => return Err(fault(&error)),
    })
}

/// This computer as the pass reads it.
struct Observed<'a> {
    machine: &'a Machine,
    /// The router's ops directory: the fleet policy and its hosts.
    ops: &'a Path,
    /// This computer's fleet host name.
    local: &'a str,
    /// What the lifecycle steps need to start a successor.
    ctx: &'a Ctx,
    /// The daemon's workers and what they say, as of the latest session list.
    workers: RefCell<Value>,
    background: RefCell<Background>,
}

impl Observed<'_> {
    /// The newest transcript of a session: a worktree switch moves it between project folders.
    fn transcript(&self, session_id: &str) -> Option<(SystemTime, PathBuf)> {
        if session_id.is_empty()
            || !session_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return None;
        }
        fs::read_dir(self.machine.config.join("projects"))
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

impl WatchHost for Observed<'_> {
    /// The sessions of this computer. A daemon roster that is there but cannot be read fails
    /// the call: every background session would otherwise look dead.
    fn sessions(&self) -> io::Result<Vec<Value>> {
        let rows = self.machine.roster()?;
        if !session_rows(&rows) {
            return Err(io::Error::other("agents roster holds no session rows"));
        }
        // Read after the rows, so a worker started meanwhile is not missed, and kept:
        // `is_running` judges the rows against this one checked copy.
        let proc_root = var("PLANGRAPH_PROC_ROOT").unwrap_or_else(|| "/proc".into());
        let (workers, background) =
            match daemon::judge(&self.machine.daemon_roster(), Path::new(&proc_root)) {
                Daemon::Workers(workers) => (workers, Background::Known),
                Daemon::Gone => (Value::Null, Background::NoDaemon),
                Daemon::Silent(why) => (Value::Null, Background::Silent(why)),
                Daemon::Broken(why) => return Err(io::Error::other(why)),
            };
        *self.workers.borrow_mut() = workers;
        *self.background.borrow_mut() = background;
        Ok(rows)
    }

    /// What `sessions` found of the daemon.
    fn background(&self) -> Background {
        self.background.borrow().clone()
    }

    /// The successor step that `ready` runs.
    fn recycle(&self, marker: &Path) -> Outcome {
        successor::run(self.machine, self.ctx, marker)
    }

    /// Whether the daemon or the process table shows the session running.
    fn is_running(&self, row: &Value) -> bool {
        row_is_live(row, &self.workers.borrow(), &process_start)
    }

    /// The system clock.
    fn unix_time(&self) -> f64 {
        self.machine.now()
    }

    /// The sessions of every enabled host of the launch policy, each read on its own.
    fn other_hosts(&self) -> Result<Vec<(String, HostView)>, String> {
        let policy = crate::host_policy::load(Some(&self.ops.join(FILENAME)))?;
        let local = self.local;
        // A host without an SSH route stays in the list as unknown: left out, nobody would hear
        // that it is not checked.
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

    /// Put one line into the router's inbox.
    fn deliver(&self, line: &str) -> bool {
        self.machine.stored_alert(line)
    }
}

/// Run one pass on this computer and print its decisions.
pub(in crate::session::restart) fn main(
    machine: &Machine,
    ctx: &Ctx,
    args: &[String],
    ops: &Path,
) -> i32 {
    let apply = match args {
        [] => false,
        [flag] if flag == "--apply" => true,
        _ => {
            eprintln!("usage: session-lifecycle context-watchdog [--apply]");
            return 2;
        }
    };
    // Without the ops directory or a named policy file there is no list of hosts to read.
    if !ops.is_dir() && var("FLEET_HOST_POLICY").is_none() {
        let error = format!(
            "fleet ops directory {} unavailable. Set PLANGRAPH_FLEET_OPS to the router ops directory",
            ops.display()
        );
        // A dry run tells nobody.
        if apply {
            machine.alert(&error);
        } else {
            eprintln!("context-watchdog: {error}");
        }
        return 1;
    }
    let home = std::env::home_dir().unwrap_or_default();
    let watch = super::Watch {
        state: ctx.state.clone(),
        guard: super::super::card::guard_dir(&home),
        policy: crate::session::policy::load(&ops.join(FILENAME)),
    };
    let observed = Observed {
        machine,
        ops,
        local: &ctx.host,
        ctx,
        workers: RefCell::default(),
        background: RefCell::default(),
    };
    let report = super::pass(&observed, &watch, apply);
    for line in &report.lines {
        println!("{line}");
    }
    report.code
}
