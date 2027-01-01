//! Which background workers a computer runs. The daemon starts on demand and removes its
//! roster when it ends, so a missing roster file together with no running daemon is proof of
//! no workers. Everything else that is not a readable roster stays unknown.

use super::{
    machine::{check_daemon_roster, names_processes},
    HostView,
};
use crate::session::restart::lifecycle::session_rows;
use serde_json::Value;
use std::{fs, io, os::unix::fs::MetadataExt, path::Path};

/// What one computer is asked: its session rows, then whether a daemon of the user runs
/// (`pgrep`'s exit code) and the roster (`none`: no such file; `error`; `file` and its bytes).
pub(super) const LIST_COMMAND: &str = r#"claude agents --json --all || exit
f=${CLAUDE_DAEMON_ROSTER:-${CLAUDE_CONFIG_DIR:-$HOME/.claude}/daemon/roster.json}
printf '\n@@plangraph-daemon\n'
pgrep -u "$(id -u)" -f '^(([^ ]*/)?node )?[^ ]*claude[^ ]* daemon run( |$)' >/dev/null 2>&1; printf '%s\n' "$?"
if c=$(LC_ALL=C cat -- "$f" 2>&1); then printf 'file\n%s\n' "$c"; else case $c in *'No such file or directory') printf 'none\n';; *) printf 'error\n';; esac; fi"#;
/// The line between the session rows and the daemon probe.
const PROBE_MARK: &str = "\n@@plangraph-daemon\n";

/// What says whether background sessions of this computer have workers.
pub(in crate::session::restart) enum Daemon {
    /// The roster's worker map.
    Workers(Value),
    /// No roster and no daemon: there are no background workers.
    Gone,
    /// No roster, but a daemon runs or the processes cannot be read.
    Silent(String),
    /// A roster that is there and cannot be read or parsed.
    Broken(String),
}

/// Judge this computer by its roster and, when there is none, by its process list.
pub(in crate::session::restart) fn judge(roster: &Path, proc_root: &Path) -> Daemon {
    match check_daemon_roster(roster) {
        Ok(Value::Null) => {}
        Ok(workers) => return Daemon::Workers(workers),
        Err(error) => return Daemon::Broken(error.to_string()),
    }
    match running(proc_root) {
        Ok(false) => Daemon::Gone,
        Ok(true) => Daemon::Silent("a daemon runs without a roster".into()),
        Err(error) => Daemon::Silent(format!("process list unreadable: {error}")),
    }
}

/// Whether a `claude daemon run` process of this user runs.
fn running(proc_root: &Path) -> io::Result<bool> {
    // SAFETY: geteuid takes no argument and cannot fail.
    let user = unsafe { libc::geteuid() };
    // A process that ends while it is read is no daemon; every other fault is one of ours.
    let gone = |error: &io::Error| {
        error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
    };
    for entry in fs::read_dir(proc_root)? {
        let entry = entry?;
        let numbered = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.bytes().all(|b| b.is_ascii_digit()));
        if !numbered {
            continue;
        }
        let read = entry.metadata().and_then(|info| {
            if info.uid() != user {
                return Ok(Vec::new());
            }
            fs::read(entry.path().join("cmdline"))
        });
        match read {
            Ok(line) if is_daemon(&line) => return Ok(true),
            Ok(_) => {}
            Err(error) if gone(&error) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

/// Whether a command line is Claude's program followed by `daemon run`. A shell or a prompt
/// that only holds these words is none.
fn is_daemon(line: &[u8]) -> bool {
    // A process may rewrite its title into one argument, so words are split at both.
    let text = String::from_utf8_lossy(line).replace('\0', " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let claude = |word: &str| word.contains("claude");
    let after = match words.as_slice() {
        [first, script, ..]
            if Path::new(first).file_name().is_some_and(|n| n == "node") && claude(script) =>
        {
            2
        }
        [first, ..] if claude(first) => 1,
        _ => return false,
    };
    words.get(after..after + 2) == Some(&["daemon", "run"][..])
}

/// Read one other computer's answer. Without a daemon and a roster its background records
/// are marked `ended_record`; a background record that nothing can judge leaves the computer
/// unverifiable.
pub(super) fn answer(stdout: &[u8]) -> HostView {
    let text = String::from_utf8_lossy(stdout);
    let (list, probe) = match text.split_once(PROBE_MARK) {
        Some((list, probe)) => (list, Some(probe)),
        None => (&*text, None),
    };
    let Some(mut rows) = serde_json::from_str::<Vec<Value>>(list)
        .ok()
        .filter(|rows| session_rows(rows))
    else {
        return HostView::Unverifiable("no session list in the answer".into());
    };
    let Some(probe) = probe.filter(|_| rows.iter().any(background)) else {
        return HostView::Rows(rows);
    };
    let mut parts = probe.splitn(3, '\n');
    let (daemon, kind, content) = (parts.next(), parts.next(), parts.next());
    let why = match (daemon, kind) {
        (_, Some("file")) => {
            let workers = content.and_then(|c| serde_json::from_str::<Value>(c).ok());
            if workers.is_some_and(|doc| names_processes(&doc["workers"])) {
                return HostView::Rows(rows);
            }
            "daemon roster malformed"
        }
        // `pgrep` exits 1 only when nothing matched.
        (Some("1"), Some("none")) => {
            for row in rows.iter_mut().filter(|row| background(row)) {
                row["ended_record"] = Value::Bool(true);
            }
            return HostView::Rows(rows);
        }
        (Some("0"), Some("none")) => "a daemon runs without a roster",
        (_, Some("none")) => "the daemon cannot be looked for",
        _ => "daemon roster unreadable",
    };
    HostView::Unverifiable(why.into())
}

/// A background row that claims to run: only the daemon can say whether it does.
pub(super) fn background(row: &Value) -> bool {
    row["status"].as_str().is_none_or(str::is_empty)
        && matches!(row["state"].as_str(), Some("working" | "blocked"))
}
