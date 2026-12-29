//! The successor step of `context_guard.py ready`: the ready marker names a checked
//! handoff and card; this starts the role from them directly, proves the start and
//! alerts once when it cannot. The watchdog stays the safety net behind it.

use super::{
    context_watch::{remote_live, unknown_placement, HostView},
    lifecycle::{
        claim_stamp, launch_spec, lock_role, own_role, read_json, role_stopped, session_id,
        sha256_of, spec_host_is_local, start_role, stop_verified, Ctx, Host, LockError, IDLE_MIN,
    },
    newer::{RemotePeer, RolePeers},
};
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

/// Find local peers the ready handoff may leave running, or explain which peer blocks it.
fn idle_peers(
    host: &dyn Host,
    ctx: &Ctx,
    rows: &[Value],
    role: &str,
    peers: &RolePeers<'_>,
) -> Result<Vec<String>, String> {
    let mut idle = Vec::new();
    for row in rows
        .iter()
        .filter(|row| peers.matches(row) && host.live(row))
    {
        let peer = session_id(row);
        if !peers.is_older(row)
            || !spec_host_is_local(row, &ctx.host)
            || row["status"] != "idle"
            || matches!(row["state"].as_str(), Some("working" | "blocked"))
            || host
                .peer_window(peer)
                .is_none_or(|window| host.attended(peer, window))
            || !host
                .idle_s(peer)
                .is_some_and(|s| s > (IDLE_MIN * 60) as f64)
        {
            return Err(format!("live session {peer} of {role}"));
        }
        idle.push(peer.to_owned());
    }
    Ok(idle)
}

/// Start the ready successor under the role lock after rechecking its local and remote peers.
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
    if let Err(why) = idle_peers(
        host,
        ctx,
        &rows,
        &role,
        &RolePeers::read(&ctx.state, &role, own),
    ) {
        return Outcome::Skipped(why);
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
    let locked_rows = match host.roster() {
        Ok(rows) => rows,
        Err(e) => return fail(host, &role, format!("agents roster unreadable: {e}")),
    };
    let outgoing = locked_rows.iter().find(|row| session_id(row) == sid);
    let role_peers = RolePeers::read(&ctx.state, &role, outgoing.unwrap_or(own));
    let peers = match idle_peers(host, ctx, &locked_rows, &role, &role_peers) {
        Ok(peers) => peers,
        Err(why) => return Outcome::Skipped(why),
    };
    let views = match host.other_hosts(&ctx.host) {
        Ok(views) => views,
        Err(reason) => return fail(host, &role, format!("fleet roster unavailable: {reason}")),
    };
    let unknown = views
        .iter()
        .filter(|(_, view)| !matches!(view, HostView::Rows(_)))
        .map(|(name, _)| name.as_str());
    if let Some(silent) = unknown_placement(spec["host"].as_str(), unknown) {
        return Outcome::Skipped(format!("recorded on {silent}, which is unknown"));
    }
    let remote_rows = views
        .iter()
        .filter_map(|(_, view)| match view {
            HostView::Rows(rows) => Some(rows),
            _ => None,
        })
        .flatten()
        .filter(|row| remote_live(row));
    if let Some(peer) = role_peers.remote(remote_rows) {
        let reason = |row: &Value| {
            let name = row["name"].as_str().unwrap_or_else(|| session_id(row));
            format!("remote session {name} of {role} may be live")
        };
        return match peer {
            RemotePeer::Owner(row) => Outcome::Skipped(reason(row)),
            RemotePeer::Older(row) => fail(host, &role, reason(row)),
        };
    }
    if !peers.is_empty()
        && !(outgoing.is_some() && marker["handoff_sha256"].is_string() && verified_card(&marker))
    {
        return Outcome::Skipped(format!(
            "live session {} of {role}; no verified ready session and card",
            peers[0]
        ));
    }
    if let Err(reason) = host.handoff_check() {
        return fail(host, &role, reason);
    }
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
