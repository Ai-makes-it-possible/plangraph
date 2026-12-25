//! What the restart pass remembers of each role, which running session is one of a role,
//! and which of its conversations is the newest.

use super::live::Session;
use crate::session::{
    policy,
    restart::lifecycle::{counter_of, Host},
    role_of,
};
use pg_worker_core::run::record_io::atomic_write_private_in_existing_dir;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, fs, io, path::Path};

/// What is remembered of a role; the fields of the earlier script's file, so its memory and
/// its limits carry over.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Role {
    pub name: String,
    pub sid: String,
    pub cwd: String,
    pub args: Vec<String>,
    pub pid: Value,
    pub seen: Value,
    pub missed: u32,
    pub tries: Vec<f64>,
    pub alarm: Value,
    /// A missing conversation was told.
    pub told: bool,
    /// Conversations this role has had, newest last.
    pub known: Vec<String>,
}

pub(super) type Memory = BTreeMap<String, Role>;

/// The role's launch record, when there is one.
pub(super) fn record(state: &Path, role: &str) -> Value {
    policy::load_newest(&state.join("launch").join(format!("{role}.json")))
        .filter(Value::is_object)
        .unwrap_or_default()
}

/// Whether a running session belongs to the role: by its name, or by a conversation the
/// role has had or its launch record names.
pub(super) fn of_role(session: &Session, role: &str, known: &Role, record: &Value) -> bool {
    let row = serde_json::json!({"name": session.name});
    counter_of(&row, role).is_some()
        || role_of(&session.name) == role
        || !session.sid.is_empty()
            && (record["session_id"] == session.sid.as_str()
                || known.sid == session.sid
                || known.known.contains(&session.sid))
}

/// The counter of a session name of the role.
pub(super) fn counter(name: &str, role: &str) -> u64 {
    counter_of(&serde_json::json!({"name": name}), role).unwrap_or(0)
}

/// `base` with each flag of `over`, given as flag and value pairs, set to that value.
fn overlaid(base: &[String], over: &[String]) -> Vec<String> {
    let named = |arg: &str| {
        let flag = arg.split_once('=').map_or(arg, |(flag, _)| flag);
        over.chunks(2).any(|pair| pair[0] == flag)
    };
    let mut kept = Vec::new();
    let mut dropping = false;
    for arg in base {
        if arg.starts_with('-') {
            dropping = named(arg);
        }
        if !dropping {
            kept.push(arg.clone());
        }
    }
    kept.extend_from_slice(over);
    kept
}

/// The conversation to resume: the newest of the role that has an assistant turn. A launch
/// record with a higher counter is newer than what was last seen live.
pub(super) fn conversation(
    host: &dyn Host,
    role: &str,
    known: &Role,
    record: &Value,
) -> Option<Role> {
    let text = |key: &str| record[key].as_str().unwrap_or_default().to_owned();
    let mut args = Vec::new();
    for (flag, key) in [
        ("--mcp-config", "mcp"),
        ("--model", "model"),
        ("--effort", "effort"),
    ] {
        if !text(key).is_empty() {
            args.extend([flag.to_owned(), text(key)]);
        }
    }
    let named = Some(text("session_name")).filter(|n| !n.is_empty());
    let name = named.unwrap_or_else(|| role.to_owned());
    let newer = counter(&name, role) > counter(&known.name, role);
    let launched = Role {
        name,
        sid: text("session_id"),
        cwd: text("cwd"),
        // A newer launch keeps what its record names; the rest it shares with the last seen.
        args: if newer {
            overlaid(&known.args, &args)
        } else if known.args.is_empty() {
            args
        } else {
            known.args.clone()
        },
        ..Role::default()
    };
    let order = if newer {
        [launched, known.clone()]
    } else {
        [known.clone(), launched]
    };
    order
        .into_iter()
        .find(|c| !c.sid.is_empty() && host.assistant_turn(&c.sid))
}

/// Write the memory whole or not at all.
pub(super) fn save(dir: &Path, memory: &Memory) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec(memory)?;
    atomic_write_private_in_existing_dir(&dir.join("sessions.json"), &bytes)?;
    // The new name is on disk too.
    fs::File::open(dir)?.sync_all()
}

/// The first minute and a half of an hour: a pass runs once a minute, so one or two do.
pub(super) fn early_in_the_hour(now: f64) -> bool {
    now.rem_euclid(3600.0) < 90.0
}

/// Whether to push an alert that `marker` notes as told. It is true when the marker was just
/// written, and early in an hour where it cannot be written.
pub(super) fn tell_once(marker: &Path, now: f64) -> bool {
    if marker.exists() {
        return false;
    }
    let noted = marker
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(marker, ""));
    noted.is_ok() || early_in_the_hour(now)
}
