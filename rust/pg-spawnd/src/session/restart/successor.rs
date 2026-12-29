//! The successor step of `context_guard.py ready`: the ready marker names a checked
//! handoff and card; this starts the role from them directly, proves the start and
//! alerts once when it cannot. The watchdog stays the safety net behind it.

use super::lifecycle::{
    claim_stamp, in_role, launch_spec, lock_role, own_role, read_json, role_stopped, session_id,
    sha256_of, start_role, stop_verified, Ctx, Host, LockError,
};
use super::newer::after_ready;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    /// The successor was started and proven; the ready session was stopped.
    Started(String),
    /// Nothing was launched, for this reason (not an error: another launcher acted).
    Skipped(String),
    /// A launch was needed and failed; one alert was raised.
    Failed(String),
}

fn resolved(base: &Path, value: &Value) -> Option<PathBuf> {
    let path = Path::new(value.as_str().filter(|s| !s.is_empty())?);
    Some(if path.is_absolute() {
        path.to_owned()
    } else {
        base.join(path)
    })
}

/// The handoff to start from once its bytes match the hash the marker recorded at ready:
/// the snapshot, else the original while it still has that hash. Err names why neither does.
pub fn verified_handoff(marker: &Value) -> Result<PathBuf, String> {
    let base = resolved(Path::new("/"), &marker["cwd"]).unwrap_or_else(|| PathBuf::from("/"));
    let expected = marker["handoff_sha256"].as_str();
    let mut problems = Vec::new();
    for key in ["handoff_snapshot", "handoff"] {
        let Some(path) = resolved(&base, &marker[key]) else {
            continue;
        };
        match (sha256_of(&path), expected) {
            (None, _) => problems.push(format!("{key} {} unreadable", path.display())),
            (Some(_), None) if key == "handoff" => return Ok(path), // a marker with no hash: unverified original
            (Some(_), None) => problems.push(format!("{key} has no handoff_sha256")),
            (Some(found), Some(want)) if found == want => return Ok(path),
            (Some(_), Some(_)) => problems.push(format!(
                "{key} {} does not match handoff_sha256",
                path.display()
            )),
        }
    }
    Err(problems.join("; "))
}

/// Use the checked card's timestamp, with the ready marker as a legacy fallback.
pub(super) fn ready_at(marker: &Value) -> Option<f64> {
    let card_at = || {
        let path = resolved(Path::new(marker["cwd"].as_str()?), &marker["card_snapshot"])?;
        let hash = marker["card_sha256"].as_str()?;
        if sha256_of(&path).as_deref() != Some(hash) {
            return None;
        }
        let text = crate::session::paths::read_text(&path).ok()?;
        let (_, stamp) = super::card::card_header(&text)?;
        Some(super::card::card_date(stamp)?.and_utc().timestamp_millis() as f64)
    };
    card_at().or_else(|| {
        marker["ts"]
            .as_f64()
            .filter(|at| *at > 0.0)
            .map(|at| at * 1000.0)
    })
}

/// Start a checked handoff once and stop the outgoing session after proof.
pub fn run(host: &dyn Host, ctx: &Ctx, marker_path: &Path) -> Outcome {
    let Some(marker) = read_json(marker_path) else {
        return Outcome::Skipped("ready marker unreadable".to_owned());
    };
    let Some(sid) = marker["session_id"].as_str() else {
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
    let handoff = match verified_handoff(&marker) {
        Ok(path) => path,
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
    // A launcher that held the lock before may have started a successor.
    let rows = match host.roster() {
        Ok(rows) => rows,
        Err(e) => return fail(host, &role, format!("agents roster unreadable: {e}")),
    };
    let current = launch_spec(&ctx.state, &role);
    let recorded = current
        .as_ref()
        .and_then(|spec| spec["session_id"].as_str());
    let card_at = ready_at(&marker);
    let peers = rows
        .iter()
        .filter(|row| session_id(row) != sid && in_role(row, &role, recorded) && host.live(row));
    for peer in peers {
        let id = session_id(peer);
        if after_ready(peer, own, &role, card_at) {
            return Outcome::Skipped(format!("newer live session {id} of {role}"));
        }
        let name = peer["name"].as_str().unwrap_or(id);
        eprintln!("ready successor {role}: leaving existing session {name} ({id}) running");
    }
    if let Err(reason) = host.handoff_check(sid, &role) {
        return fail(host, &role, reason);
    }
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
