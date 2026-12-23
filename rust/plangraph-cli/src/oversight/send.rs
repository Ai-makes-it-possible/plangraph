//! Handing urgent lines to the fleet bus within the time the run has left.
use super::collect::REMOTE_TIMEOUT;
use super::finding::Finding;
use super::inbox::{entries, private_dirs};
use pg_worker_core::bus_receipt::receipt_id;
use pg_worker_core::host_command::output_before;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// No send of a run ends later than this after its start; the unit stops it after 90 s.
pub(super) const RUN_LIMIT: Duration = Duration::from_secs(75);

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

/// The sender of one run's urgent lines. No send ends after `end`: a recipient gets at most
/// the limit of one command, and no more than its share of what is left among those to come.
pub(super) fn bus<'a>(
    home: &'a Path,
    spool: PathBuf,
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
        if budget.is_zero() {
            return Err("no time left to send in this run".into());
        }
        let began = Instant::now();
        let result = push(home, &spool, role, message, began + *budget);
        *budget = budget.saturating_sub(began.elapsed());
        result
    }
}

/// Send only this line through the local fleet bus client. The client drains its spool before
/// it takes a new message, so it gets one of our own; what it could only queue there moves to
/// the shared spool, where any later send drains it.
fn push(
    home: &Path,
    spool: &Path,
    role: &str,
    message: &str,
    deadline: Instant,
) -> Result<(), String> {
    let own = spool.join("oversight");
    private_dirs(&own)?;
    // Also what an interrupted run left behind.
    give_back(&own, spool);
    let mut command = Command::new(home.join(".local/bin/fleet-msg"));
    command.args(["send", role, message]);
    command.env("FLEET_MSG_SPOOL", &own);
    let reply = output_before(&mut command, REMOTE_TIMEOUT, Some(deadline));
    give_back(&own, spool);
    let reply = reply.map_err(|e| e.to_string())?;
    if receipt_id(&String::from_utf8_lossy(&reply)).is_some() {
        Ok(())
    } else {
        Err("fleet-msg gave no receipt: the line is queued, not sent".into())
    }
}

/// Move the queued messages of our own spool into the shared one; one that does not move now
/// is tried again at the next send.
fn give_back(own: &Path, shared: &Path) {
    for path in entries(own, false).unwrap_or_default() {
        if path.extension().is_some_and(|ext| ext == "json") {
            if let Some(name) = path.file_name() {
                let _ = std::fs::rename(&path, shared.join(name));
            }
        }
    }
}
