//! The successor step of `context_guard.py ready`: the ready marker names a checked
//! handoff and card; this starts the role from them directly, proves the start and
//! alerts once when it cannot. The watchdog stays the safety net behind it.

use super::lifecycle::{
    claim_stamp, in_role, launch_spec, lock_role, other_live, own_role, read_json, role_stopped,
    session_id, sha256_of, spec_host_is_local, start_role, started_at, stop_verified, Ctx, Host,
    LockError,
};
use super::newer::older;
use crate::record_file::open_record;
use serde_json::Value;
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Distinguish absent evidence from unreadable evidence, including dangling links.
fn optional_file(path: &Path) -> Option<Option<fs::File>> {
    match open_record(path) {
        Ok(file) => Some(Some(file)),
        Err(err) if err.kind() == ErrorKind::NotFound => Some(None),
        _ => None,
    }
}

/// A lease may extend to an hour. All copies of the peer's transcript must be quiet.
fn peer_idle(config: &Path, guard: &Path, id: &str) -> Option<()> {
    let now = SystemTime::now();
    if !crate::session::request::valid_id(id) {
        return None;
    }
    if let Some(file) = optional_file(&guard.join(format!("{id}.attended.json")))? {
        let modified = file.metadata().ok()?.modified().ok()?;
        let issued = modified.duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
        let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
        let until = serde_json::from_reader::<_, Value>(file).ok()?["until"].as_f64()?;
        if until > now || !(issued..=issued + 3600.0).contains(&until) {
            return None;
        }
    }
    let transcript = format!("{id}.jsonl");
    let quiet_since = now.checked_sub(Duration::from_secs(1800))?;
    let mut found = false;
    for entry in fs::read_dir(config.join("projects")).ok()? {
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_file() {
            continue;
        }
        if let Some(file) = optional_file(&entry.path().join(&transcript))? {
            if file.metadata().ok()?.modified().ok()? >= quiet_since {
                return None;
            }
            found = true;
        }
    }
    found.then_some(())
}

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

/// Pin the verified card path and both hashes for the deferred session command.
fn ready_card(marker: &Value) -> Option<String> {
    let cwd = Path::new(marker["cwd"].as_str()?);
    let card = marker["card_sha256"].as_str()?;
    let handoff = marker["handoff_sha256"].as_str()?;
    let path = ["card_snapshot", "card"]
        .into_iter()
        .filter_map(|key| resolved(cwd, &marker[key]))
        .find(|path| sha256_of(path).as_deref() == Some(card))?;
    Some(format!(
        "{}{card}:{handoff}:{}",
        super::card::READY_CARD,
        path.display()
    ))
}

/// Run a verified ready handover under the role lock.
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
    let spec = launch_spec(&ctx.state, &role);
    let ready_at = marker["ts"].as_f64().unwrap_or_default();
    let local = |spec: &Value| spec_host_is_local(spec, &ctx.host);
    let config = ctx
        .ready_config
        .as_deref()
        .filter(|_| marker["v"] == 2 && ready_at > 0.0 && ready_at <= host.now())
        .filter(|_| spec.as_ref().is_some_and(local));
    let handoff = config.map(|_| verified_handoff(&marker));
    let bound = handoff
        .as_ref()
        .filter(|result| result.is_ok())
        .and_then(|_| ready_card(&marker));
    let guard = super::card::attendance_dir(&std::env::home_dir().unwrap_or_default());
    let mut admitted = Vec::new();
    let blocker = |id: &str| format!("live session {id} of {role}");
    let mut check_peers = |rows: &[Value], report| {
        let Some(config) = config.filter(|_| bound.is_some()) else {
            return other_live(host, rows, &ctx.state, &role, sid)
                .map(session_id)
                .map_or(Ok(()), |id| Err(blocker(id)));
        };
        let outgoing = rows.iter().find(|r| session_id(r) == sid);
        let current = launch_spec(&ctx.state, &role);
        let record = current.as_ref().and_then(|s| s["session_id"].as_str());
        let eligible = current.as_ref().is_some_and(local);
        for row in rows {
            let peer = session_id(row);
            // Remember admitted peers across renames and pending launch records.
            let known = admitted.iter().any(|id| id == peer);
            if peer == sid || !(known || in_role(row, &role, record)) || !host.live(row) {
                continue;
            }
            if !eligible
                || !outgoing.is_some_and(|own| older(row, own, &role, None))
                || started_at(row) >= ready_at * 1000.0
                || !local(row)
                || row["status"] != "idle"
                || matches!(row["state"].as_str(), Some("working" | "blocked"))
                || peer_idle(config, &guard, peer).is_none()
            {
                return Err(blocker(peer));
            }
            if !known {
                admitted.push(peer.to_owned());
            }
            if report {
                println!("ready successor {role}: left idle session {peer} running");
            }
        }
        Ok(())
    };
    if let Err(why) = check_peers(&rows, false) {
        return Outcome::Skipped(why);
    }
    let handoff = match handoff.unwrap_or_else(|| verified_handoff(&marker)) {
        Ok(path) => path,
        Err(why) => {
            return fail(
                host,
                &role,
                format!("no verified handoff, no launch: {why}"),
            )
        }
    };
    let Some(spec) = spec else {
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
            if let Err(why) = check_peers(&rows, false) {
                return Outcome::Skipped(why);
            }
        }
        Err(e) => return fail(host, &role, format!("agents roster unreadable: {e}")),
    }
    if let Err(reason) = host.handoff_check() {
        return fail(host, &role, reason);
    }
    if let Err(reason) = claim_stamp(&ctx.state, &role, &handoff, host.now()) {
        return Outcome::Skipped(reason);
    }
    let admit = |argv: &mut Vec<String>| {
        if let Some(card) = &bound {
            let rows = host
                .roster()
                .map_err(|e| format!("agents roster unreadable: {e}"))?;
            check_peers(&rows, true)?;
            argv.extend(["--card".into(), card.clone()]);
        }
        Ok(())
    };
    match start_role(host, ctx, &role, &spec, &handoff, admit) {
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
