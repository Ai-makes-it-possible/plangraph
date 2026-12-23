//! A required role with no live session is started again from its restart record. Absence
//! is only ever proven for this computer: a role placed elsewhere is not ours to start.

use super::{notes::Seen, HostView, Watch, WatchHost};
use crate::session::restart::lifecycle::{
    claim_stamp, in_role, launch_spec, lock_role, read_json, role_stopped, spec_host_is_local,
    start_role, write_json, LockError,
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// At most one respawn per role inside this window.
pub(super) const WINDOW_S: f64 = 1800.0;

/// A row of another computer counts as live unless it says that it ended. Its processes
/// cannot be checked from here, so doubt means live: no second session is started.
fn remote_live(row: &Value) -> bool {
    row["status"].as_str().is_some_and(|s| !s.is_empty()) && row["state"] != "done"
        || matches!(row["state"].as_str(), Some("working" | "blocked"))
}

/// Where each required role was last seen on another computer. A role whose last place went
/// silent is unknown, not absent.
fn places(state: &Path) -> Value {
    read_json(&state.join("context-watchdog.places.json")).unwrap_or_else(|| json!({}))
}

/// Remember on which computer each live role was seen.
fn note_places(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    rows: &[Value],
    views: &[(String, HostView)],
) -> Value {
    let state = &watch.ctx.state;
    let mut doc = places(state);
    for role in &watch.roles {
        if live(host, watch, role, rows, &[]) {
            doc[role] = Value::Null;
        } else if let Some((name, _)) = views
            .iter()
            .find(|view| live(host, watch, role, &[], std::slice::from_ref(view)))
        {
            doc[role] = json!(name);
        }
    }
    doc
}

/// Whether the role was last seen on a computer that is unknown now.
fn last_place_unknown(places: &Value, role: &str, views: &[(String, HostView)]) -> bool {
    views
        .iter()
        .any(|(name, view)| places[role] == name.as_str() && !matches!(view, HostView::Rows(_)))
}

/// Whether any computer that answered lists a live session of the role.
fn live(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    role: &str,
    rows: &[Value],
    views: &[(String, HostView)],
) -> bool {
    let record = launch_spec(&watch.ctx.state, role)
        .and_then(|s| s["session_id"].as_str().map(str::to_owned));
    let record = record.as_deref();
    rows.iter()
        .any(|r| in_role(r, role, record) && host.live(r))
        || views.iter().any(|(_, view)| match view {
            HostView::Rows(rows) => rows
                .iter()
                .any(|r| in_role(r, role, record) && remote_live(r)),
            _ => false,
        })
}

/// The newest handoff the role left: its record's, the restart record's or the shutdown pair's.
fn newest_handoff(state: &Path, role: &str, spec: &Value, restart: &str) -> Option<PathBuf> {
    let named = restart
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("Restart from handoff "))
        .and_then(|rest| rest.split(". ").next())
        .map(|path| path.trim_end_matches('.').to_owned());
    let pair = read_json(&state.join("boot-resume").join(format!("{role}.pair.json")));
    [
        spec["handoff"].as_str().map(str::to_owned),
        named,
        pair.and_then(|p| p["handoff"].as_str().map(str::to_owned)),
    ]
    .into_iter()
    .flatten()
    .map(PathBuf::from)
    .filter_map(|path| {
        let info = fs::metadata(&path).ok().filter(|m| m.is_file())?;
        Some((info.modified().unwrap_or(SystemTime::UNIX_EPOCH), path))
    })
    .max()
    .map(|(_, path)| path)
}

/// Start the role; Err holds why it did not start.
fn respawn(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    role: &str,
    spec: &Value,
    handoff: &Path,
    stamps: &Path,
) -> Result<Option<String>, String> {
    let ctx = watch.ctx;
    let _lock = match lock_role(&ctx.state, role) {
        Ok(lock) => lock,
        Err(LockError::Busy) => return Ok(None),
        Err(LockError::Io(e)) => return Err(format!("role lock unusable: {e}")),
    };
    // Under the lock everything that proves the absence is read once more.
    if role_stopped(&ctx.state, role) {
        return Ok(None);
    }
    let rows = host
        .roster()
        .map_err(|e| format!("agents roster unreadable: {e}"))?;
    let views = host.other_hosts()?;
    if live(host, watch, role, &rows, &views)
        || last_place_unknown(&places(&ctx.state), role, &views)
    {
        return Ok(None);
    }
    host.handoff_check()?;
    if claim_stamp(&ctx.state, role, handoff, host.now()).is_err() {
        return Ok(None);
    }
    let mut doc = read_json(stamps).unwrap_or_else(|| json!({}));
    doc[role] = json!(host.now());
    write_json(stamps, &doc).map_err(|e| format!("respawn record unwritable: {e}; no launch"))?;
    start_role(host, ctx, role, spec, handoff).map(Some)
}

/// Look at every required role and return the lines to print.
pub(super) fn recover(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    seen: &mut Seen,
    rows: &[Value],
    views: &[(String, HostView)],
    apply: bool,
) -> Vec<String> {
    let state = &watch.ctx.state;
    let stamps = state.join("context-watchdog.respawns.json");
    let mut lines = Vec::new();
    let places = note_places(host, watch, rows, views);
    if apply {
        if let Err(error) = write_json(&state.join("context-watchdog.places.json"), &places) {
            eprintln!("context-watchdog: role places not stored: {error}");
        }
    }
    for role in &watch.roles {
        let spec = launch_spec(state, role);
        if role_stopped(state, role)
            || spec
                .as_ref()
                .is_some_and(|s| !spec_host_is_local(s, &watch.ctx.host))
        {
            continue;
        }
        if last_place_unknown(&places, role, views) {
            continue;
        }
        let missing = format!("respawn|{role}|no-record");
        if live(host, watch, role, rows, views) {
            seen.forget(&missing);
            continue;
        }
        let restart = fs::read_to_string(state.join("launch").join(format!("{role}.restart.md")));
        let ready = spec.zip(restart.ok()).and_then(|(spec, restart)| {
            let handoff = newest_handoff(state, role, &spec, &restart)?;
            Some((spec, handoff))
        });
        let Some((spec, handoff)) = ready else {
            let line = format!("required role {role} has no live session and no restart record with a readable handoff; no launch -> relaunch by hand");
            lines.push(format!("{role}: ALERT ({line})"));
            if apply {
                seen.once(host, &missing, &line);
            }
            continue;
        };
        let last = read_json(&stamps).and_then(|d| d[role.as_str()].as_f64());
        if last.is_some_and(|at| (0.0..WINDOW_S).contains(&(host.now() - at))) {
            lines.push(format!(
                "{role}: WAIT respawned a short while ago; no second launch"
            ));
            continue;
        }
        let from = handoff.display();
        if !apply {
            lines.push(format!(
                "{role}: RESPAWN (no live session) handoff={from} [dry-run]"
            ));
            continue;
        }
        match respawn(host, watch, role, &spec, &handoff, &stamps) {
            Ok(Some(id)) => lines.push(format!("{role}: respawned, session {id}")),
            Ok(None) => {}
            Err(why) => {
                let line = format!("required role {role}: respawn from {from} failed: {why}");
                lines.push(format!("{role}: ALERT ({line})"));
                host.deliver(&line);
            }
        }
    }
    lines
}
