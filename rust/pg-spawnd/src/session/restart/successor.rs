//! The successor step of `context_guard.py ready`: the ready marker names a checked
//! handoff and card; this starts the role from them directly, proves the start and
//! alerts once when it cannot. The watchdog stays the safety net behind it.

use super::lifecycle::{
    claim_stamp, launch_spec, lock_role, other_live, own_role, role_stopped, session_id,
    start_role, stop_verified, Ctx, Host, LockError,
};
use pg_worker_core::ready_pair::{verify, write_late_notes, Marker};
use std::path::Path;

#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    /// The successor was started and proven; the ready session was stopped.
    Started(String),
    /// Nothing was launched, for this reason (not an error: another launcher acted).
    Skipped(String),
    /// A launch was needed and failed; one alert was raised.
    Failed(String),
}

pub fn run(host: &dyn Host, ctx: &Ctx, marker_path: &Path) -> Outcome {
    let Ok(marker) = Marker::read(marker_path) else {
        return Outcome::Skipped("ready marker unreadable".to_owned());
    };
    let Some(sid) = marker.doc["session_id"].as_str() else {
        return Outcome::Skipped("ready marker names no session".to_owned());
    };
    let rows = match host.roster() {
        Ok(rows) => rows,
        Err(e) => return fail(host, sid, format!("agents roster unreadable: {e}")),
    };
    let Some(own) = rows.iter().find(|r| session_id(r) == sid) else {
        return Outcome::Skipped(format!("session {sid} is not in the agents roster"));
    };
    let role = own_role(&ctx.state, own);
    // Another live session of the role (older or newer, interactive or resumed) already owns it.
    if let Some(other) = other_live(host, &rows, &ctx.state, &role, sid) {
        return Outcome::Skipped(format!("live session {} of {role}", session_id(other)));
    }
    let handoff = match verify(&marker.doc) {
        Ok(pair) => pair.handoff,
        Err(why) => {
            return fail(
                host,
                &role,
                format!("no verified handoff, no launch: {why}"),
            )
        }
    };
    let Some(spec) = launch_spec(&ctx.state, &role) else {
        return fail(
            host,
            &role,
            format!(
                "no launch spec for {role}; relaunch by hand from {}",
                handoff.display()
            ),
        );
    };
    let _lock = match lock_role(&ctx.state, &role) {
        Ok(lock) => lock,
        Err(LockError::Busy) => {
            return Outcome::Skipped("another launcher holds the role lock".to_owned())
        }
        Err(LockError::Io(e)) => return fail(host, &role, format!("role lock unusable: {e}")),
    };
    // An operator stop that raced this ready keeps the role down.
    if role_stopped(&ctx.state, &role) {
        return Outcome::Skipped("role deliberately stopped".to_owned());
    }
    // Under the lock the roster is read again: a launcher that held it before may have started one.
    match host.roster() {
        Ok(rows) => {
            if let Some(other) = other_live(host, &rows, &ctx.state, &role, sid) {
                return Outcome::Skipped(format!("live session {} of {role}", session_id(other)));
            }
        }
        Err(e) => return fail(host, &role, format!("agents roster unreadable: {e}")),
    }
    if let Err(reason) = host.handoff_check() {
        return fail(host, &role, reason);
    }
    // The pair is checked again under the lock, from the marker as it was first read.
    if Marker::read(marker_path).map_or(true, |now| now.sha256 != marker.sha256) {
        return Outcome::Skipped("ready marker changed; its own successor step acts".to_owned());
    }
    let pair = match verify(&marker.doc) {
        Ok(pair) => pair,
        Err(why) => {
            return fail(
                host,
                &role,
                format!("no verified handoff, no launch: {why}"),
            )
        }
    };
    // A child or subagent that started after `ready` is not on the card.
    if let Some(Err(reason)) = pair.card.as_deref().map(|card| host.children_check(card)) {
        return fail(host, &role, reason);
    }
    // Without the late notes the successor would not see the edits, so the predecessor
    // stays and the restart tries again.
    if let Err(error) = write_late_notes(&marker, &pair) {
        return fail(
            host,
            &role,
            format!("late notes not written, no launch: {error}"),
        );
    }
    let handoff = pair.handoff;
    if let Err(reason) = claim_stamp(&ctx.state, &role, &handoff, host.now()) {
        return Outcome::Skipped(reason);
    }
    match start_role(host, ctx, &role, &spec, &handoff) {
        Ok(id) => {
            // The ready session has handed the role over; the watchdog stops it too, but a
            // session that stays live (an interactive one) is reported.
            if !stop_verified(host, sid) {
                host.alert(&format!(
                    "ready successor {role}: session {sid} is still live after the stop"
                ));
            }
            Outcome::Started(id)
        }
        Err(reason) => fail(
            host,
            &role,
            format!("successor not started from {}: {reason}", handoff.display()),
        ),
    }
}

fn fail(host: &dyn Host, who: &str, reason: String) -> Outcome {
    host.alert(&format!("ready successor {who}: {reason}"));
    Outcome::Failed(reason)
}
