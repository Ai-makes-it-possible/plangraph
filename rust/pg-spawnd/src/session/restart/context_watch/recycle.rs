//! The recycle step of the pass: a session whose handoff is ready gets its successor from
//! the step `ready` calls. It is held back only by what could live where nobody can read.

use super::{
    decide::{name_of, spec_for},
    notes::Seen,
    Watch, WatchHost,
};
use crate::session::{
    placement::name_is_local,
    restart::{
        lifecycle::{in_role, launch_spec, own_role, read_json, session_id},
        newer::{after_ready, older},
        successor::{ready_at, Outcome},
    },
};
use pg_worker_core::run::record_io::atomic_write_private_in_existing_dir;
use serde_json::{json, Map, Value};
use std::{fs, io, path::Path};

/// Tries for one handoff inside `WINDOW_S`; then one alert.
const TRIES: usize = 3;
const WINDOW_S: f64 = 3600.0;

/// What the pass knows of the places it cannot judge and of other computers.
pub(super) struct Around<'a> {
    /// Computers that gave no session list.
    pub unknown: Vec<&'a str>,
    /// Live rows of other computers.
    pub elsewhere: Vec<&'a Value>,
    /// Records of this computer whose liveness could not be judged.
    pub unjudged: Vec<&'a Value>,
}

/// Recycle one ready session, or say why not. A handoff whose successor was started is not
/// started again; one that keeps failing is tried `TRIES` times an hour and told once.
pub(super) fn recycle(
    host: &dyn WatchHost,
    watch: &Watch,
    seen: &mut Seen,
    row: &Value,
    around: &Around<'_>,
    apply: bool,
    lines: &mut Vec<String>,
) -> io::Result<()> {
    let (name, sid) = (name_of(row), session_id(row));
    let marker = watch.guard.join(format!("{sid}.ready.json"));
    let ready = read_json(&marker).unwrap_or_default();
    if ready["session_id"] != sid {
        lines.push(format!(
            "{name}: not recycled (ready marker names a different session)"
        ));
        return Ok(());
    }
    if let Some(why) = held(watch, row, around, ready_at(&ready), lines) {
        lines.push(format!("{name}: not recycled ({why})"));
        return Ok(());
    }
    if !apply {
        lines.push(format!("{name}: RECYCLE (ready handoff) [dry-run]"));
        return Ok(());
    }
    let handoff = format!("{}@{}", ready["handoff"], ready["ts"]);
    let path = watch.state.join("context-watchdog.recycles.json");
    let mut record: Map<String, Value> = read_json(&path)
        .and_then(|doc| doc.as_object().cloned())
        .unwrap_or_default();
    let prior = record.get(sid).filter(|e| e["handoff"] == handoff.as_str());
    if prior.is_some_and(|e| e["started"].is_string()) {
        return Ok(());
    }
    let now = host.unix_time();
    let mut tries: Vec<f64> = prior
        .and_then(|e| e["tries"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .filter(|at| now - at < WINDOW_S)
        .collect();
    if tries.len() >= TRIES {
        let line = format!(
            "{name}: successor not started after {TRIES} tries in an hour -> relaunch by hand"
        );
        seen.once(host, &format!("{name}|{sid}#recycle"), &line);
        return Ok(());
    }
    // The try is on disk before the launch: a pass that dies in it has still counted it.
    let before = tries.clone();
    tries.push(now);
    record.insert(sid.into(), json!({"handoff": handoff, "tries": tries}));
    keep(&path, &record)?;
    match host.recycle(&marker) {
        Outcome::Started(id) => {
            lines.push(format!("{name}: recycled, successor {id}"));
            record[sid]["started"] = json!(id);
        }
        Outcome::Skipped(why) => {
            lines.push(format!("{name}: not recycled ({why})"));
            record[sid]["tries"] = json!(before);
        }
        Outcome::Failed(why) => lines.push(format!("{name}: recycle failed ({why})")),
    }
    keep(&path, &record)
}

/// Write the record of tries whole, and on disk before it counts.
fn keep(path: &Path, record: &Map<String, Value>) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    atomic_write_private_in_existing_dir(path, &serde_json::to_vec(record)?)
}

/// Why this role must wait: it is recorded on a computer that cannot be read, or a session of
/// it that is not older may live elsewhere.
fn held(
    watch: &Watch,
    row: &Value,
    around: &Around<'_>,
    card_at: Option<f64>,
    lines: &mut Vec<String>,
) -> Option<String> {
    let (_, spec) = spec_for(&watch.state, row);
    let place = spec.as_ref().and_then(|s| s["host"].as_str());
    if let Some(silent) = place.and_then(|p| around.unknown.iter().find(|h| name_is_local(p, h))) {
        return Some(format!("recorded on {silent}, which is unknown"));
    }
    let role = own_role(&watch.state, row);
    let record =
        launch_spec(&watch.state, &role).and_then(|s| s["session_id"].as_str().map(str::to_owned));
    let peer = |other: &&Value| {
        session_id(other) != session_id(row) && in_role(other, &role, record.as_deref())
    };
    if let Some(other) = around
        .unjudged
        .iter()
        .copied()
        .filter(peer)
        .find(|other| !older(other, row, &role, record.as_deref()))
    {
        return Some(format!("{} of {role} may be live", name_of(other)));
    }
    for other in around.elsewhere.iter().copied().filter(peer) {
        if after_ready(other, row, &role, card_at) {
            return Some(format!("newer live session {} of {role}", name_of(other)));
        }
        lines.push(format!(
            "{}: leaving existing session {} of {role} running",
            name_of(row),
            name_of(other)
        ));
    }
    None
}
