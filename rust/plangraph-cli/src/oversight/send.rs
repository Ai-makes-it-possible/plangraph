//! Handing urgent lines to the fleet bus within the time the run has left.
use super::collect::REMOTE_TIMEOUT;
use super::finding::Finding;
use super::inbox::{entries, private_dirs, read_json, Store};
use super::runner::deliver;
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
    home: &Path,
    spool: &Path,
    urgent: &[Finding],
    end: Instant,
) -> Result<Option<Vec<String>>, String> {
    private_dirs(&store.root)?;
    let _lock = match atomic::try_lock(&store.root.join("delivery")) {
        Ok(lock) => lock,
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    // What an earlier run left behind, before any client of this one can drain it.
    give_back(&spool.join(STAGING), spool);
    let unrecorded = deliver(store, urgent, bus(home, spool, urgent, end));
    drain(home, spool, end);
    Ok(Some(unrecorded))
}

/// The sender of one run's urgent lines. No send ends after `end`: a recipient gets at most
/// the limit of one command, and no more than its share of what is left among those to come.
pub(super) fn bus<'a>(
    home: &'a Path,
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
        let result = push(home, spool, role, message, *budget, end);
        *budget = budget.saturating_sub(began.elapsed());
        result
    }
}

/// Run the local fleet bus client on a spool of ours. The command ends at the sooner of its own
/// `limit` and the run's `end`; past the end nothing starts.
fn client(
    home: &Path,
    staging: &Path,
    args: &[&str],
    limit: Duration,
    end: Instant,
) -> Result<String, String> {
    let mut command = Command::new(home.join(".local/bin/fleet-msg"));
    command.args(args).env("FLEET_MSG_SPOOL", staging);
    if limit.is_zero() || Instant::now() >= end {
        return Err("no time left to send in this run".into());
    }
    let reply = output_before(&mut command, limit, Some(end)).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// Send only this line. The client drains its spool before it takes a new message, so it gets
/// the staging folder; what it could only queue there moves to the shared spool.
fn push(
    home: &Path,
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
    let reply = client(home, &staging, &["send", role, message], limit, end);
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
fn drain(home: &Path, spool: &Path, end: Instant) {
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
        let reply = client(home, &staging, &args, REMOTE_TIMEOUT, end);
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
