//! `session-lifecycle revive`: every required role that had a session and has none in two
//! looks gets its own newest conversation back, in a tmux session and scope of its own.
//! Sessions are read from the running processes. A newer session of a role, however it was
//! started, wins; a role is never started beside one.

#[cfg(test)]
mod limit_tests;
mod live;
pub(super) mod machine;
mod memory;
mod start;
#[cfg(test)]
mod tests;

use super::lifecycle::{lock_role, role_stopped, spec_host_is_local, Host};
use chrono::DateTime;
use live::{Live, Session};
use memory::{
    conversation, counter, early_in_the_hour, of_role, record, save, tell_once, Memory, Role,
};
use serde_json::Value;
use start::{prompt, Shell, Start};
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

/// Looks without a session before a role counts as ended.
const LOOKS: u32 = 2;
const TRIES_PER_HOUR: usize = 3;
const BETWEEN_TRIES_S: f64 = 180.0;
const MIN_FREE_MB: u64 = 2000;
/// The wait after a start, before it is looked at and the next role is started.
const SETTLE_S: f64 = 5.0;
/// Conversations remembered per role.
const KNOWN: usize = 8;
/// After a boot the terminal restore goes first; the pass starts nothing this long.
pub(super) const BOOT_QUIET_S: f64 = 900.0;

/// What the pass reads and where it keeps its memory.
pub(super) struct Revive<'a> {
    pub host: &'a dyn Host,
    pub shell: &'a dyn Shell,
    /// Claude's configuration directory.
    pub config: PathBuf,
    pub proc_root: PathBuf,
    /// The pass's memory: `sessions.json`, `off`, `ignore`, `revive.log`.
    pub memory: PathBuf,
    /// The routing state directory: launch and stop records, role locks.
    pub state: PathBuf,
    pub program: PathBuf,
    /// This computer's fleet host name.
    pub local: String,
    pub roles: Vec<String>,
    pub boot_quiet_s: f64,
}

/// The printed decisions and the exit code.
#[derive(Default)]
pub(super) struct Report {
    pub lines: Vec<String>,
    pub code: i32,
}

/// A number from a `/proc` file: the word after `key`, or the first word.
fn proc_number(root: &Path, file: &str, key: Option<&str>) -> Option<f64> {
    let text = fs::read_to_string(root.join(file)).ok()?;
    let word = match key {
        Some(key) => text
            .lines()
            .find_map(|l| l.strip_prefix(key))?
            .split_whitespace()
            .next(),
        None => text.split_whitespace().next(),
    };
    word?.parse().ok()
}

/// `HH:MM UTC` of a Unix time.
fn clock(seconds: f64, format: &str) -> String {
    DateTime::from_timestamp(seconds as i64, 0)
        .map_or_else(String::new, |t| t.format(format).to_string())
}

impl Revive<'_> {
    /// Print a decision and, when applying, keep it in the log.
    fn say(&self, report: &mut Report, apply: bool, line: String) {
        if apply {
            let when = clock(self.host.now(), "%m-%d %H:%M:%S UTC");
            let _ = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.memory.join("revive.log"))
                .and_then(|mut log| writeln!(log, "{when} {line}"));
        }
        report.lines.push(line);
    }

    /// Say it and raise it.
    fn alert(&self, report: &mut Report, apply: bool, line: String) {
        if apply {
            self.host.alert(&format!("revive: {line}"));
        }
        self.say(report, apply, line);
    }

    /// Raise an alert that is told once. The memory that notes it is written first; where it
    /// cannot be, the alert is pushed only early in an hour, not at every pass.
    fn alert_noted(&self, report: &mut Report, apply: bool, memory: &Memory, line: String) {
        if !apply || save(&self.memory, memory).is_ok() || early_in_the_hour(self.host.now()) {
            self.alert(report, apply, line);
        } else {
            self.say(report, apply, line);
        }
    }

    /// The `off` file or a stop of the role: nothing of it is started.
    fn switched_off(&self, role: &str) -> bool {
        self.memory.join("off").exists() || role_stopped(&self.state, role)
    }

    /// The running sessions, without the names the `ignore` file lists.
    fn running(&self) -> io::Result<Live> {
        let ignored = match fs::read_to_string(self.memory.join("ignore")) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        let mut live = live::read(&self.config, &self.proc_root)?;
        live.sessions
            .retain(|s| !ignored.lines().any(|name| name.trim() == s.name));
        Ok(live)
    }

    /// The memory of earlier passes. Err: it is there and cannot be read.
    fn memory_of_roles(&self) -> Result<Memory, String> {
        match fs::read(self.memory.join("sessions.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Memory::new()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Why nothing may be started now, apart from the role's own limits.
    fn wait_reason(&self) -> Option<String> {
        match proc_number(&self.proc_root, "uptime", None) {
            Some(up) if up > self.boot_quiet_s => {}
            Some(up) => return Some(format!("booted {up:.0} s ago")),
            None => return Some("uptime unreadable".to_owned()),
        }
        match proc_number(&self.proc_root, "meminfo", Some("MemAvailable:")) {
            Some(kilobytes) if kilobytes as u64 / 1024 >= MIN_FREE_MB => None,
            Some(kilobytes) => Some(format!("only {} MB free", kilobytes as u64 / 1024)),
            None => Some("free memory unreadable".to_owned()),
        }
    }
}

/// One pass. Without `apply` it only prints.
pub(super) fn pass(revive: &Revive<'_>, apply: bool) -> Report {
    let mut report = Report::default();
    if let Err(fault) = run(revive, apply, &mut report) {
        report.lines.push(format!("revive: {fault}"));
        report.code = 1;
    }
    report
}

/// The pass behind `pass`; an error ends it before anything more is started.
fn run(revive: &Revive<'_>, apply: bool, report: &mut Report) -> Result<(), String> {
    let _pass = if apply {
        match lock_role(&revive.state, "revive-pass") {
            Ok(lock) => Some(lock),
            Err(_) => return Err("another pass is running or its lock is unusable".into()),
        }
    } else {
        None
    };
    let told = revive.memory.join("unreadable.told");
    let read = revive
        .memory_of_roles()
        .map_err(|e| format!("memory of the roles unreadable: {e}"))
        .and_then(|memory| {
            let live = revive
                .running()
                .map_err(|e| format!("running sessions unreadable: {e}"))?;
            Ok((memory, live))
        });
    let (mut memory, live) = match read {
        Ok(read) => read,
        Err(fault) => {
            // Told once: the pass runs every minute.
            if apply && tell_once(&told, revive.host.now()) {
                revive
                    .host
                    .alert(&format!("revive: {fault}; nothing is started"));
            }
            return Err(fault);
        }
    };
    if apply {
        let _ = fs::remove_file(&told);
    }
    for role in &revive.roles {
        one(revive, role, &live, &mut memory, apply, report)?;
    }
    if apply {
        save(&revive.memory, &memory).map_err(|e| format!("memory not written: {e}"))?;
    }
    Ok(())
}

/// Remember the newest running session of a role that says which conversation it has.
fn remember(revive: &Revive<'_>, role: &str, mine: &[&Session], known: &mut Role) {
    let newest = mine
        .iter()
        .filter(|s| s.recorded && !s.sid.is_empty())
        .max_by(|a, b| {
            (counter(&a.name, role), a.started)
                .partial_cmp(&(counter(&b.name, role), b.started))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    if let Some(session) = newest {
        known.name = if session.name.is_empty() {
            role.to_owned()
        } else {
            session.name.clone()
        };
        known.sid = session.sid.clone();
        known.cwd = session.cwd.clone();
        known.args = session.args.clone();
        known.pid = session.pid.into();
        known.seen = revive.host.now().into();
        known.known.retain(|sid| sid != &session.sid);
        known.known.push(session.sid.clone());
        let extra = known.known.len().saturating_sub(KNOWN);
        known.known.drain(..extra);
    }
    known.missed = 0;
    known.told = false;
}

/// Decide one required role and start it when it is due.
fn one(
    revive: &Revive<'_>,
    role: &str,
    live: &Live,
    memory: &mut Memory,
    apply: bool,
    report: &mut Report,
) -> Result<(), String> {
    let record = record(&revive.state, role);
    if !spec_host_is_local(&record, &revive.local) {
        return Ok(());
    }
    let mut known = memory.get(role).cloned().unwrap_or_default();
    let mine: Vec<&Session> = live
        .sessions
        .iter()
        .filter(|s| of_role(s, role, &known, &record))
        .collect();
    let now = revive.host.now();
    known.tries.retain(|at| now - at < 3600.0);
    if !mine.is_empty() {
        if known.missed > 0 {
            revive.say(report, apply, format!("BACK {role}"));
        }
        remember(revive, role, &mine, &mut known);
    } else if role_stopped(&revive.state, role) {
        known.missed = 0;
    } else if let Some(why) = &live.unjudged {
        revive.say(report, apply, format!("WAIT {role}: {why}"));
    } else {
        known.missed = known.missed.saturating_add(1);
        if known.missed == 1 {
            revive.say(
                report,
                apply,
                format!("ENDED {role} {}", known.name).trim().into(),
            );
        }
        // A dry run shows the start an ended role gets, without waiting for the looks.
        if (known.missed >= LOOKS || !apply) && !revive.memory.join("off").exists() {
            due(revive, role, &record, &mut known, memory, apply, report)?;
        }
    }
    if known.tries.len() < TRIES_PER_HOUR {
        known.alarm = Value::Bool(false);
    }
    memory.insert(role.to_owned(), known);
    Ok(())
}

/// A role that has ended: start it within its limits, or say why not.
fn due(
    revive: &Revive<'_>,
    role: &str,
    record: &Value,
    known: &mut Role,
    memory: &mut Memory,
    apply: bool,
    report: &mut Report,
) -> Result<(), String> {
    let now = revive.host.now();
    let found =
        conversation(revive.host, role, known, record).filter(|c| Path::new(&c.cwd).is_dir());
    let Some(found) = found else {
        if !known.told {
            let line = format!(
                "{role}: no session is live and no conversation with its directory is on disk; \
                 start it by hand"
            );
            known.told = true;
            memory.insert(role.to_owned(), known.clone());
            revive.alert_noted(report, apply, memory, line);
        }
        return Ok(());
    };
    if known.tries.len() >= TRIES_PER_HOUR {
        if known.alarm != true {
            let line = format!(
                "ALARM {role}: {TRIES_PER_HOUR} starts in an hour and no session stays live; \
                 start it by hand"
            );
            known.alarm = Value::Bool(true);
            memory.insert(role.to_owned(), known.clone());
            revive.alert_noted(report, apply, memory, line);
        }
        return Ok(());
    }
    if known
        .tries
        .last()
        .is_some_and(|at| now - at < BETWEEN_TRIES_S)
    {
        return Ok(());
    }
    if let Some(why) = revive.wait_reason() {
        revive.say(report, apply, format!("WAIT {role}: {why}"));
        return Ok(());
    }
    if !apply {
        let looks = if known.missed < LOOKS {
            ", after another look"
        } else {
            ""
        };
        report
            .lines
            .push(format!("START {role} {} [dry-run{looks}]", found.name));
        return Ok(());
    }
    // The lock of every launcher of a role; under it the processes are read again.
    let Ok(_lock) = lock_role(&revive.state, role) else {
        revive.say(
            report,
            apply,
            format!("WAIT {role}: another launcher holds it"),
        );
        return Ok(());
    };
    // A stop or the switch may have been made since this pass looked.
    if revive.switched_off(role) {
        return Ok(());
    }
    let again = revive
        .running()
        .map_err(|e| format!("running sessions unreadable: {e}"))?;
    if again.unjudged.is_some()
        || again
            .sessions
            .iter()
            .any(|s| of_role(s, role, known, record))
    {
        return Ok(());
    }
    // The try is on disk before the start: a pass that dies in it has still counted it.
    known.tries.push(now);
    memory.insert(role.to_owned(), known.clone());
    save(&revive.memory, memory).map_err(|e| format!("memory not written, no start: {e}"))?;
    let seen = known.seen.as_f64().unwrap_or(now);
    let program = revive.program.display().to_string();
    let request = Start {
        program: &program,
        name: &found.name,
        cwd: &found.cwd,
        sid: &found.sid,
        args: &found.args,
        prompt: prompt(&found.name, &clock(seen, "%H:%M UTC")),
    };
    match start::start(revive.shell, &|| revive.host.wait(SETTLE_S), &request) {
        Ok(()) => revive.say(report, apply, format!("START {role} {}", found.name)),
        Err(why) => {
            let line = format!("START {role} {} failed: {why}", found.name);
            revive.alert(report, apply, line);
        }
    }
    Ok(())
}
