//! Handing urgent lines to the fleet bus within the time the run has left.
use super::collect::REMOTE_TIMEOUT;
use super::config::{Check, RUNNER_PERIOD};
use super::finding::{one_line, Finding, Severity, Signal};
use super::inbox::{entries, private_dirs, read_json, Reading, Store};
use super::outbox::{deliver, live, CANNOT_START};
use super::runner::{blind_check, reading, Runtime};
use crate::atomic;
use pg_worker_core::bus_receipt::receipt_id;
use pg_worker_core::host_command::output_before;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// No send of a run ends later than this after its start; the unit stops it after 90 s.
pub(super) const RUN_LIMIT: Duration = Duration::from_secs(75);
/// The folder, inside the spool, where the client writes the one line of a send.
pub(super) const STAGING: &str = "oversight";

/// The fleet-msg client's spool: its setting, else its place under the state folder.
pub(super) fn spool_dir<'a>(setting: impl Fn(&str) -> Option<&'a str>, home: &Path) -> PathBuf {
    let set = |name| setting(name).filter(|value| !value.is_empty());
    set("FLEET_MSG_SPOOL").map_or_else(
        || {
            let state = set("XDG_STATE_HOME");
            let state = state.map_or_else(|| home.join(".local/state"), PathBuf::from);
            state.join("plangraph/fleet-msg")
        },
        PathBuf::from,
    )
}

/// Deliver the urgent lines of one run, then drain the shared spool. The delivery has a lock of
/// its own, so that two runs never send at the same time: a run that finds it taken sends
/// nothing, leaves every line due and returns `None`. Else the receipts it could not write.
pub(super) fn delivery(
    store: &Store,
    runtime: &Runtime,
    now: i64,
    spool: &Path,
    urgent: &[Finding],
    end: Instant,
    log: &mut dyn FnMut(&str),
) -> Result<Option<Vec<String>>, String> {
    private_dirs(&store.root)?;
    let _lock = match atomic::try_lock(&store.root.join("delivery")) {
        Ok(lock) => lock,
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    // What an earlier run left behind, before any client of this one can drain it.
    give_back(&spool.join(STAGING), spool);
    let program = crate::fleet_client::path(&runtime.home, &runtime.env).unwrap_or_else(|error| {
        // A config that cannot be read must not silence the lines that say so.
        log(&format!(
            "NOTIFY-CONFIG {error}; the default client is used"
        ));
        crate::fleet_client::unset_path(&runtime.home, &runtime.env)
    });
    let waiting = live(store, urgent)?;
    if let Some(why) = crate::fleet_client::missing(&program) {
        report_client(store, runtime, now, &program, Some(why), &waiting, log)?;
        return Ok(Some(Vec::new()));
    }
    // This run sends its lines anew: an older queued copy of them would only repeat them.
    withdraw(spool);
    let (mut stopped, mut reached) = (None, BTreeSet::new());
    let mut bus = bus(&program, spool, &waiting, end);
    let send = |role: &str, message: &str| {
        let sent = bus(role, message);
        match &sent {
            Ok(()) => {
                reached.insert(role.to_owned());
            }
            Err(error) if error.starts_with(CANNOT_START) => stopped = Some(error.clone()),
            Err(_) => {}
        }
        sent
    };
    let unrecorded = deliver(store, &waiting, now, send, log);
    // A client that could not start leaves only the lines of the roles it did not reach.
    let left: Vec<_> = waiting
        .iter()
        .filter(|line| !line.to.iter().all(|role| reached.contains(role)))
        .cloned()
        .collect();
    let why = stopped.as_deref();
    report_client(store, runtime, now, &program, why, &left, log)?;
    if why.is_none() {
        drain(&program, spool, end);
    }
    Ok(Some(unrecorded))
}

/// One finding and one log line for a client that the waiting lines cannot go out with, however
/// many they are; a run with a client that works clears the finding.
fn report_client(
    store: &Store,
    runtime: &Runtime,
    now: i64,
    program: &Path,
    why: Option<&str>,
    waiting: &[Finding],
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let summary = match (why, waiting.first()) {
        (Some(why), Some(first)) => {
            let summary = format!(
                "fleet-msg client at {} on {} {why}; {} lines wait",
                program.display(),
                runtime.host,
                waiting.len()
            );
            log(&format!("NOTIFY-FAILED {} {summary}", first.id));
            Some(summary)
        }
        // Nothing to send says nothing about a client that cannot be used.
        (Some(_), None) => return Ok(()),
        (None, _) => None,
    };
    let signal = summary.map(|text| Signal::new("client", Severity::Warn, &one_line(&text, 300)));
    let default = Check::meta_blind();
    let blind = blind_check(&runtime.config, &default);
    store.edit(|inbox| {
        let reading = Reading {
            clear_after: 1,
            ..reading(&runtime.host, blind, Some("client"), now, 0)
        };
        inbox.observe(&reading, signal.into_iter().collect());
        Ok(())
    })
}

/// File the receipts a delivery could not write as a finding of the run; one without any clears it.
pub(super) fn record_unrecorded(
    store: &Store,
    runtime: &Runtime,
    now: i64,
    unrecorded: &[String],
) -> Result<(), String> {
    let default = Check::meta_blind();
    let blind = blind_check(&runtime.config, &default);
    let signals = unrecorded.first().map(|first| {
        let count = unrecorded.len();
        let text = format!("oversight delivery: {count} receipt writes failed, {first}");
        Signal::new("delivery", Severity::Warn, &one_line(&text, 150))
    });
    store.edit(|inbox| {
        let period = RUNNER_PERIOD;
        let reading = reading(&runtime.host, blind, Some("delivery"), now, period);
        let change = inbox.observe(&reading, signals.into_iter().collect());
        // The next run sends it: this one's delivery is over.
        inbox.owe(&change.urgent);
        Ok(())
    })
}

/// The names of the queued messages that hold lines of ours.
const QUEUED: &str = "queued.list";

/// Remember what the client only queued, before it moves to the shared spool.
fn note_queued(staging: &Path) {
    let messages = entries(staging, false).unwrap_or_default();
    let names: String = messages
        .iter()
        .filter(|path| is_message(path))
        .filter_map(|path| path.file_name()?.to_str())
        .map(|name| format!("{name}\n"))
        .collect();
    if !names.is_empty() {
        let list = staging.join(QUEUED);
        let earlier = std::fs::read_to_string(&list).unwrap_or_default();
        // Whole or not at all: a cut list would forget the names of earlier copies.
        let _ = atomic::write(&list, (earlier + &names).as_bytes());
    }
}

/// Take our own queued messages out of the shared spool: their lines are still due, so a bus
/// that stays down holds one copy of each.
fn withdraw(spool: &Path) {
    let staging = spool.join(STAGING);
    if displaced(&staging) {
        return;
    }
    let list = staging.join(QUEUED);
    let Ok(names) = std::fs::read_to_string(&list) else {
        return;
    };
    for name in names.lines() {
        let name = Path::new(name);
        if name.file_name() == Some(name.as_os_str()) && is_message(name) {
            let _ = std::fs::remove_file(spool.join(name));
        }
    }
    let _ = std::fs::remove_file(list);
}

/// The sender of one run's urgent lines. No send ends after `end`: a recipient gets at most
/// the limit of one command, and no more than its share of what is left among those to come.
pub(super) fn bus<'a>(
    program: &'a Path,
    spool: &'a Path,
    urgent: &[Finding],
    end: Instant,
) -> impl FnMut(&str, &str) -> Result<(), String> + 'a {
    let recipients = urgent.iter().flat_map(|finding| finding.to.iter().cloned());
    let mut waiting: BTreeSet<String> = recipients.collect();
    let mut budgets = BTreeMap::<String, Duration>::new();
    move |role, message| {
        let budget = budgets.entry(role.to_owned()).or_insert_with(|| {
            let to_come = u32::try_from(waiting.len().max(1)).unwrap_or(u32::MAX);
            waiting.remove(role);
            let share = end.saturating_duration_since(Instant::now()) / to_come;
            share.min(REMOTE_TIMEOUT)
        });
        let began = Instant::now();
        let result = push(program, spool, role, message, *budget, end);
        *budget = budget.saturating_sub(began.elapsed());
        result
    }
}

/// Run the local fleet bus client on a spool of ours. The command ends at the sooner of its own
/// `limit` and the run's `end`; past the end nothing starts.
fn client(
    program: &Path,
    staging: &Path,
    args: &[&str],
    limit: Duration,
    end: Instant,
) -> Result<String, String> {
    let mut command = Command::new(program);
    command.args(args).env("FLEET_MSG_SPOOL", staging);
    if limit.is_zero() || Instant::now() >= end {
        return Err("no time left to send in this run".into());
    }
    let reply = output_before(&mut command, limit, Some(end)).map_err(|error| {
        // Only a program that did not start carries an error of the system.
        match error.raw_os_error() {
            Some(_) => format!("{CANNOT_START}: {error}"),
            None => error.to_string(),
        }
    })?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// Send only this line. The client drains its spool before it takes a new message, so it gets
/// the staging folder; what it could only queue there moves to the shared spool.
fn push(
    program: &Path,
    spool: &Path,
    role: &str,
    message: &str,
    limit: Duration,
    end: Instant,
) -> Result<(), String> {
    let staging = spool.join(STAGING);
    if displaced(&staging) {
        return Err("the staging folder is not a directory".into());
    }
    private_dirs(&staging)?;
    let reply = client(program, &staging, &["send", role, message], limit, end);
    note_queued(&staging);
    give_back(&staging, spool);
    let reply = reply?;
    if receipt_id(&reply).is_some() {
        Ok(())
    } else if reply.split_whitespace().next() == Some("queued") {
        Err("fleet-msg queued the line, not sent".into())
    } else {
        Err("delivery not confirmed".into())
    }
}

/// One pass over the shared spool with the time that is left. The client drains only when it
/// sends, so each queued message is sent again under its own id, which the receiver drops when
/// it already has it, and only a receipt for that id removes it. A recipient that gives none is
/// not tried again in this pass.
fn drain(program: &Path, spool: &Path, end: Instant) {
    let staging = spool.join(STAGING);
    let mut unreached = BTreeSet::new();
    let mut queued = entries(spool, false).unwrap_or_default();
    queued.sort();
    for path in queued {
        if Instant::now() >= end {
            break;
        }
        let Some(name) = path.file_name().filter(|_| is_message(&path)) else {
            continue;
        };
        let Ok(Some(entry)) = read_json::<Value>(&path) else {
            continue;
        };
        let [Some(id), Some(to), Some(text)] =
            ["msg_id", "to", "text"].map(|field| entry[field].as_str())
        else {
            continue;
        };
        if unreached.contains(to) || displaced(&staging) || private_dirs(&staging).is_err() {
            continue;
        }
        let args = ["send", "--msg-id", id, "--", to, text];
        let reply = client(program, &staging, &args, REMOTE_TIMEOUT, end);
        // The client's own copy of a message that stays queued: the shared one keeps its age.
        let _ = std::fs::remove_file(staging.join(name));
        if reply.is_ok_and(|reply| receipt_id(&reply) == Some(id)) {
            let _ = std::fs::remove_file(&path);
        } else {
            unreached.insert(to.to_owned());
        }
    }
}

/// Whether something else stands in place of the staging folder: a link would lead the moves and
/// deletes of a delivery into another folder.
fn displaced(staging: &Path) -> bool {
    std::fs::symlink_metadata(staging).is_ok_and(|found| !found.is_dir())
}

fn is_message(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "json")
}

/// Move the queued messages of the staging folder into the shared spool; one that does not move
/// now is tried again at the next delivery.
fn give_back(staging: &Path, shared: &Path) {
    if displaced(staging) {
        return;
    }
    for path in entries(staging, false).unwrap_or_default() {
        if let Some(name) = path.file_name().filter(|_| is_message(&path)) {
            let _ = std::fs::rename(&path, shared.join(name));
        }
    }
}

#[cfg(test)]
#[path = "send_tests.rs"]
mod tests;
