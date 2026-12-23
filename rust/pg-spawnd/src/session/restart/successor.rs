//! The successor step of `context_guard.py ready`: the ready marker names a checked
//! handoff and card; this starts the role from them directly, proves the start and
//! alerts once when it cannot. The watchdog stays the safety net behind it.

use super::lifecycle::{
    claim_stamp, launch_spec, lock_role, other_live, own_role, read_json, role_stopped, session_id,
    sha256_of, start_role, stop_verified, Ctx, Host, LockError,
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
    /// This computer's role lock or launch stamp cannot be used: nothing was launched and one
    /// alert was raised.
    Fault(String),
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

/// The ready marker and pair a caller has judged. The successor starts from exactly these
/// bytes, or not at all.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checked {
    pub marker_sha256: String,
    pub handoff: PathBuf,
    pub handoff_sha256: String,
    pub card: PathBuf,
    pub card_sha256: String,
}

impl Checked {
    /// Whether the marker, handoff and card still hold the bytes that were judged.
    fn unchanged(&self, marker_path: &Path) -> bool {
        [
            (marker_path, &self.marker_sha256),
            (&self.handoff, &self.handoff_sha256),
            (&self.card, &self.card_sha256),
        ]
        .into_iter()
        .all(|(path, want)| sha256_of(path).as_ref() == Some(want))
    }
}

pub fn run(host: &dyn Host, ctx: &Ctx, marker_path: &Path) -> Outcome {
    start(host, ctx, marker_path, None)
}

/// The successor step for a caller that judged the pair itself (the context watchdog).
pub fn run_checked(host: &dyn Host, ctx: &Ctx, marker_path: &Path, checked: &Checked) -> Outcome {
    start(host, ctx, marker_path, Some(checked))
}

/// Start the successor of the session that wrote the ready marker.
fn start(host: &dyn Host, ctx: &Ctx, marker_path: &Path, checked: Option<&Checked>) -> Outcome {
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
    // Another live session of the role (older or newer, interactive or resumed) already owns it.
    if let Some(other) = other_live(host, &rows, &ctx.state, &role, sid) {
        return Outcome::Skipped(format!("live session {} of {role}", session_id(other)));
    }
    let verified = checked.map_or_else(|| verified_handoff(&marker), |c| Ok(c.handoff.clone()));
    let handoff = match verified {
        Ok(path) => path,
        Err(why) => {
            return fail(
                host,
                &role,
                format!("no verified handoff, no launch: {why}"),
            )
        }
    };
    let Some(mut spec) = launch_spec(&ctx.state, &role) else {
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
        Err(LockError::Io(e)) => return fault(host, &role, format!("role lock unusable: {e}")),
    };
    // An operator stop that raced this ready keeps the role down.
    if role_stopped(&ctx.state, &role) {
        return Outcome::Skipped("role deliberately stopped".to_owned());
    }
    // Under the lock the roster is read again: a launcher that held it before may have started one.
    let rows = match host.roster() {
        Ok(rows) => rows,
        Err(e) => return fail(host, &role, format!("agents roster unreadable: {e}")),
    };
    if let Some(other) = other_live(host, &rows, &ctx.state, &role, sid) {
        return Outcome::Skipped(format!("live session {} of {role}", session_id(other)));
    }
    if let Err(reason) = host.handoff_check() {
        return fail(host, &role, reason);
    }
    if let Some(checked) = checked {
        if !checked.unchanged(marker_path) {
            return Outcome::Skipped("the ready pair changed after it was checked".to_owned());
        }
        spec["checked_card"] = serde_json::json!(checked.card);
        // The launcher reads both again at every attempt.
        spec["checked_digests"] = serde_json::json!(format!(
            "{},{}",
            checked.card_sha256, checked.handoff_sha256
        ));
    }
    match claim_stamp(&ctx.state, &role, &handoff, host.now()) {
        Ok(None) => {}
        Ok(Some(reason)) => return Outcome::Skipped(reason),
        Err(why) => return fault(host, &role, why),
    }
    match start_role(host, ctx, &role, &spec, &handoff, &rows) {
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

/// Like `fail`, for a fault of this computer.
fn fault(host: &dyn Host, who: &str, reason: String) -> Outcome {
    host.alert(&format!("ready successor {who}: {reason}"));
    Outcome::Fault(reason)
}
