//! The Claude sessions that run now, read from the running processes: each session's own
//! record beside its process, and the command lines of Claude processes that have none yet.

use pg_worker_core::session_live::{exited_stat, start_time_of};
use serde_json::Value;
use std::{fs, io, os::unix::fs::MetadataExt, path::Path};

/// One running session. A process without a record has no directory and may lack an id.
#[derive(Default)]
pub(super) struct Session {
    pub pid: i64,
    pub name: String,
    pub sid: String,
    pub cwd: String,
    /// The arguments it was started with (a daemon job: the ones it respawns with).
    pub args: Vec<String>,
    pub started: f64,
    pub recorded: bool,
}

/// The running sessions, and why one more may run unseen.
#[derive(Default)]
pub(super) struct Live {
    pub sessions: Vec<Session>,
    pub unjudged: Option<String>,
}

/// A fault that only says the process ended while it was read.
fn gone(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}

/// A command line as arguments; a rewritten process title is split at spaces.
fn words(line: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(line);
    let parts: Vec<String> = text
        .trim_end_matches('\0')
        .split('\0')
        .map(str::to_owned)
        .collect();
    match parts.as_slice() {
        [one] => one.split_whitespace().map(str::to_owned).collect(),
        _ => parts,
    }
}

/// The arguments after Claude's program name, when the command line is Claude.
fn claude_args(words: &[String]) -> Option<&[String]> {
    let file = |word: &str| Path::new(word).file_name()?.to_str().map(str::to_owned);
    let first = words.first()?;
    if file(first).as_deref() == Some("claude") || first.contains("/claude/versions/") {
        return words.get(1..);
    }
    let script = words.get(1)?;
    (file(first).as_deref() == Some("node") && script.contains("claude")).then(|| &words[2..])
}

/// The value of one of these flags, as `--flag value` or `--flag=value`.
fn value(args: &[String], flags: &[&str]) -> Option<String> {
    args.iter().enumerate().find_map(|(at, arg)| {
        let (flag, given) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(f, v)| (f, Some(v)));
        if !flags.contains(&flag) {
            return None;
        }
        given
            .map(str::to_owned)
            .or_else(|| args.get(at + 1).filter(|v| !v.starts_with('-')).cloned())
    })
}

/// The start time in `<root>/<pid>/stat`. None: there is no such process, or it has exited
/// and only waits to be reaped.
fn start_of(root: &Path, pid: i64) -> io::Result<Option<String>> {
    match fs::read_to_string(root.join(pid.to_string()).join("stat")) {
        Ok(stat) => Ok(start_time_of(&stat).filter(|_| !exited_stat(&stat))),
        Err(error) if gone(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The session of one record file, if its process is the one it names.
fn recorded(config: &Path, root: &Path, record: &Value) -> io::Result<Option<Session>> {
    let text = |key: &str| record[key].as_str().unwrap_or_default().to_owned();
    let Some(pid) = record["pid"].as_i64().filter(|pid| *pid > 0) else {
        return Err(io::Error::other("a session record names no process"));
    };
    let Some(started) = start_of(root, pid)? else {
        return Ok(None);
    };
    let wanted = text("procStart");
    if !wanted.is_empty() && wanted != started {
        return Ok(None);
    }
    let job = text("jobId");
    let flags = (!job.is_empty() && !job.contains(['/', '.']))
        .then(|| fs::read(config.join("jobs").join(&job).join("state.json")).ok())
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|state| {
            let flags = state["respawnFlags"].as_array()?;
            Some(
                flags
                    .iter()
                    .filter_map(|f| f.as_str().map(str::to_owned))
                    .collect::<Vec<_>>(),
            )
        });
    let args = match flags {
        Some(flags) => flags,
        None => match fs::read(root.join(pid.to_string()).join("cmdline")) {
            Ok(line) => words(&line).into_iter().skip(1).collect(),
            Err(error) if gone(&error) => return Ok(None),
            Err(error) => return Err(error),
        },
    };
    Ok(Some(Session {
        pid,
        name: text("name"),
        sid: text("sessionId"),
        cwd: text("cwd"),
        args,
        started: record["startedAt"].as_f64().unwrap_or(0.0),
        recorded: true,
    }))
}

/// Every running session of this user. Err: the records or processes cannot be listed.
pub(super) fn read(config: &Path, root: &Path) -> io::Result<Live> {
    let mut live = Live::default();
    let records = match fs::read_dir(config.join("sessions")) {
        Ok(entries) => entries.collect::<io::Result<Vec<_>>>()?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    for entry in records {
        let path = entry.path();
        let Some(stem) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".json"))
        else {
            continue;
        };
        let read = fs::read(&path)
            .and_then(|bytes| Ok(serde_json::from_slice::<Value>(&bytes)?))
            .and_then(|record| recorded(config, root, &record));
        match read {
            Ok(Some(session)) => live.sessions.push(session),
            Ok(None) => {}
            // A broken record matters only while the process it is named after runs.
            Err(error) => {
                if stem.parse().map_or(Ok(true), |pid| {
                    start_of(root, pid).map(|found| found.is_some())
                })? {
                    live.unjudged = Some(format!("session record {stem} unreadable: {error}"));
                }
            }
        }
    }
    unrecorded(root, &mut live)?;
    Ok(live)
}

/// Add the Claude processes that have no record but name a session: one just started.
fn unrecorded(root: &Path, live: &mut Live) -> io::Result<()> {
    // SAFETY: geteuid takes no argument and cannot fail.
    let user = unsafe { libc::geteuid() };
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i64>().ok())
        else {
            continue;
        };
        if live.sessions.iter().any(|s| s.pid == pid) {
            continue;
        }
        let line = entry.metadata().and_then(|info| {
            if info.uid() != user {
                return Ok(Vec::new());
            }
            fs::read(entry.path().join("cmdline"))
        });
        let line = match line {
            Ok(line) => words(&line),
            Err(error) if gone(&error) => continue,
            Err(error) => return Err(error),
        };
        let Some(args) = claude_args(&line) else {
            continue;
        };
        let name = value(args, &["-n", "--name"]).unwrap_or_default();
        let sid = value(args, &["-r", "--resume", "--session-id"]).unwrap_or_default();
        if !name.is_empty() || !sid.is_empty() {
            live.sessions.push(Session {
                pid,
                name,
                sid,
                ..Session::default()
            });
        }
    }
    Ok(())
}
