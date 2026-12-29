//! The successor step of `context_guard.py ready`: the ready marker names a checked
//! handoff and card; this starts the role from them directly, proves the start and
//! alerts once when it cannot. The watchdog stays the safety net behind it.

use super::{
    lifecycle::{
        claim_stamp, launch_spec, live_peers, lock_role, own_role, read_json, role_stopped,
        session_id, sha256_of, spec_host_is_local, start_role, stop_verified, Ctx, Host, LockError,
    },
    newer::older,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// An older local transcript must be quiet for more than 30 minutes.
const IDLE_SECONDS: f64 = 30.0 * 60.0;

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

/// Verify a card against the hash recorded by the ready marker.
fn verified_card(marker: &Value) -> bool {
    let base = resolved(Path::new("/"), &marker["cwd"]).unwrap_or_else(|| PathBuf::from("/"));
    marker["card_sha256"].as_str().is_some_and(|expected| {
        ["card_snapshot", "card"].iter().any(|key| {
            resolved(&base, &marker[*key])
                .and_then(|path| sha256_of(&path))
                .as_deref()
                == Some(expected)
        })
    })
}

/// List exempt peers, or identify the first live peer that holds the launch.
fn check_peers(
    host: &dyn Host,
    ctx: &Ctx,
    rows: &[Value],
    role: &str,
    sid: &str,
    outgoing: Option<&Value>,
) -> Result<Vec<String>, Outcome> {
    let current = launch_spec(&ctx.state, role);
    let record = current
        .as_ref()
        .and_then(|spec| spec["session_id"].as_str());
    let committed =
        outgoing.and_then(|_| read_json(&ctx.state.join("launch").join(format!("{role}.json"))));
    let mut idle = Vec::new();
    for row in live_peers(host, rows, role, sid, record) {
        let peer = session_id(row);
        if outgoing.is_none_or(|outgoing| !older(row, outgoing, role, record))
            || peer.is_empty()
            || committed
                .as_ref()
                .and_then(|spec| spec["session_id"].as_str())
                == Some(peer)
            || !spec_host_is_local(row, &ctx.host)
            || row["status"] != "idle"
            || matches!(row["state"].as_str(), Some("working" | "blocked"))
            || host
                .peer_window(peer)
                .is_none_or(|window| host.attended(peer, window))
            || !host.idle_s(peer).is_some_and(|s| s > IDLE_SECONDS)
        {
            return Err(Outcome::Skipped(format!("live session {peer} of {role}")));
        }
        idle.push(peer.to_owned());
    }
    Ok(idle)
}

/// Start a watchdog successor only when the role has no other live local session.
pub fn run(host: &dyn Host, ctx: &Ctx, marker_path: &Path) -> Outcome {
    run_successor(host, ctx, marker_path, false)
}

/// Start a direct ready successor, allowing verified older idle local peers to stay.
pub(super) fn run_ready(host: &dyn Host, ctx: &Ctx, marker_path: &Path) -> Outcome {
    run_successor(host, ctx, marker_path, true)
}

/// Validate the handoff, check the role under its lock and prove the launch.
fn run_successor(host: &dyn Host, ctx: &Ctx, marker_path: &Path, direct_ready: bool) -> Outcome {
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
    if let Err(outcome) = check_peers(host, ctx, &rows, &role, sid, direct_ready.then_some(own)) {
        return outcome;
    }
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
    // A launcher that held the lock before us may already have started the successor.
    let locked_peers = || {
        let rows = host
            .roster()
            .map_err(|e| fail(host, &role, format!("agents roster unreadable: {e}")))?;
        let outgoing = rows
            .iter()
            .find(|row| direct_ready && session_id(row) == sid);
        let peers = check_peers(host, ctx, &rows, &role, sid, outgoing)?;
        if !peers.is_empty() && !(marker["handoff_sha256"].is_string() && verified_card(&marker)) {
            return Err(Outcome::Skipped(format!(
                "live session {} of {role}; no verified ready session and card",
                peers[0]
            )));
        }
        Ok(peers)
    };
    let peers = match locked_peers().and_then(|peers| {
        host.handoff_check()
            .map_err(|reason| fail(host, &role, reason))?;
        if peers.is_empty() {
            Ok(peers)
        } else {
            locked_peers()
        }
    }) {
        Ok(peers) => peers,
        Err(outcome) => return outcome,
    };
    if let Err(reason) = claim_stamp(&ctx.state, &role, &handoff, host.now()) {
        return Outcome::Skipped(reason);
    }
    match start_role(host, ctx, &role, &spec, &handoff) {
        Ok(id) => {
            for peer in peers {
                host.notice(&format!(
                    "ready successor {role}: left idle session {peer} running"
                ));
            }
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
