//! The successor step of `context_guard.py ready`: the ready marker names a checked
//! handoff and card; this starts the role from them directly, proves the start and
//! alerts once when it cannot. The watchdog stays the safety net behind it.

use super::lifecycle::{
    claim_stamp, in_role, launch_spec, lock_role, own_role, read_json, role_stopped, session_id,
    sha256_of, spec_host_is_local, start_role, stop_verified, Ctx, Host, LockError, IDLE_MIN,
};
use super::newer::older;
use crate::session::policy::attended_window;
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

fn idle_peers(
    host: &dyn Host,
    ctx: &Ctx,
    rows: &[Value],
    role: &str,
    sid: &str,
) -> Result<Vec<String>, String> {
    let spec = launch_spec(&ctx.state, role).unwrap_or_default();
    let committed =
        read_json(&ctx.state.join("launch").join(format!("{role}.json"))).unwrap_or_default();
    let record = spec["session_id"].as_str();
    let recorded = committed["session_id"].as_str();
    let window = attended_window(spec.get("attended_window_s"));
    let outgoing = rows.iter().find(|row| session_id(row) == sid);
    let mut idle = Vec::new();
    for row in rows {
        let peer = session_id(row);
        if peer == sid || !(in_role(row, role, record) || recorded == Some(peer)) || !host.live(row)
        {
            continue;
        }
        if peer.is_empty()
            || recorded == Some(peer)
            || !outgoing.is_some_and(|own| older(row, own, role, record))
            || !spec_host_is_local(row, &ctx.host)
            || row["status"] != "idle"
            || matches!(row["state"].as_str(), Some("working" | "blocked"))
            || host.attended(peer, window)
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
    if let Err(why) = idle_peers(host, ctx, &rows, &role, sid) {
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
    if let Err(reason) = host.handoff_check(Some((sid, &role))) {
        return fail(host, &role, reason);
    }
    // Re-read under the lock after the inbox check, immediately before claiming the launch.
    let peers = match host.roster() {
        Ok(rows) => match idle_peers(host, ctx, &rows, &role, sid) {
            Ok(peers) => peers,
            Err(why) => return Outcome::Skipped(why),
        },
        Err(e) => return fail(host, &role, format!("agents roster unreadable: {e}")),
    };
    if !peers.is_empty() && !(marker["handoff_sha256"].is_string() && verified_card(&marker)) {
        return Outcome::Skipped(format!(
            "live session {} of {role}; no verified ready card",
            peers[0]
        ));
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
