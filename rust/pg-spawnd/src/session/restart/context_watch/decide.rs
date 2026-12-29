//! What the pass does with one session: the decision table of the context watchdog. It
//! reads files only; nothing here launches, stops or writes.

use super::{Watch, WatchHost};
use crate::session::{
    paths::basename,
    policy,
    restart::lifecycle::{read_json, role_stopped, session_id},
    role_of,
};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// The role that has its own kind and launch record rules.
const ROUTER: &str = "routing";
/// A session idle this long after a hard-cap warning of this age is reported.
const IDLE_MIN: u64 = 30;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Action {
    Nothing,
    Skip,
    Alert,
    /// Start the successor of a session whose handoff is ready.
    Recycle,
}

/// One decision: what to do, the words for people and a code that picks the alert hint.
#[derive(Debug)]
pub(super) struct Decision {
    pub action: Action,
    pub why: String,
    pub reason: &'static str,
    /// The cap this context fill reached: "hard", "handoff" or "".
    pub level: &'static str,
}

impl Decision {
    /// A decision with its words and codes.
    fn new(
        action: Action,
        why: impl Into<String>,
        reason: &'static str,
        level: &'static str,
    ) -> Self {
        Self {
            action,
            why: why.into(),
            reason,
            level,
        }
    }
}

/// The name of a row, else its id.
pub(super) fn name_of(row: &Value) -> &str {
    ["name", "id"]
        .iter()
        .find_map(|key| row[*key].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("?")
}

/// A launch record that names everything a launch needs.
fn complete(spec: &Value) -> bool {
    ["model", "effort", "prompt_file"]
        .iter()
        .all(|key| spec[*key].as_str().is_some_and(|s| !s.is_empty()))
}

/// The role and launch record of a row: by the role of its name, else by the session id a
/// record names (a session renamed after launch keeps its record).
pub(super) fn spec_for(state: &Path, row: &Value) -> (String, Option<Value>) {
    let role = role_of(row["name"].as_str().unwrap_or_default()).to_owned();
    let dir = state.join("launch");
    let spec = policy::load_newest(&dir.join(format!("{role}.json"))).filter(Value::is_object);
    let sid = session_id(row);
    if spec.is_some() || sid.is_empty() {
        return (role, spec);
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    paths.sort();
    let named = paths.into_iter().find_map(|path| {
        let stem = path
            .file_name()?
            .to_str()?
            .strip_suffix(".json")
            .filter(|s| !s.ends_with(".pending"))?
            .to_owned();
        let doc = read_json(&path).filter(|d| d["session_id"] == sid)?;
        let role = doc["name"].as_str().map_or(stem, str::to_owned);
        Some((role, doc))
    });
    match named {
        Some((role, doc)) => (role, Some(doc)),
        None => (role, None),
    }
}

/// The launch record of exactly this session: the role's, unless that names another session
/// (numbered writers share it); then the session's own record, if it has one.
fn own_record(state: &Path, spec: Option<&Value>, row: &Value) -> Option<Value> {
    let sid = session_id(row);
    let spec = spec?;
    if spec["session_id"]
        .as_str()
        .is_none_or(|s| s.is_empty() || s == sid)
    {
        return Some(spec.clone());
    }
    let name = row["name"].as_str().filter(|name| basename(name))?;
    policy::load(&state.join("launch/sessions").join(format!("{name}.json")))
        .filter(|record| record["session_id"] == sid)
}

/// Decide one session of this computer. `live_roles` are the roles with a session anywhere.
pub(super) fn decide(
    host: &dyn WatchHost,
    watch: &Watch,
    row: &Value,
    live_roles: &BTreeSet<String>,
) -> Decision {
    use Action::{Alert, Nothing, Skip};
    let sid = session_id(row);
    let name_role = role_of(row["name"].as_str().unwrap_or_default());
    let (role, spec) = spec_for(&watch.state, row);
    let own = own_record(&watch.state, spec.as_ref(), row);
    // The caps the session was launched with bind it, whatever the policy says now.
    let launched_caps = own.as_ref().and_then(|s| s.get("launched_caps"));
    let caps = policy::select_caps(watch.policy.as_ref(), name_role, launched_caps);
    let (handoff_at, hard) = (caps.caps.handoff, caps.caps.hard);
    let tokens = host.context_tokens(sid);
    let marker = read_json(&watch.guard.join(format!("{sid}.ready.json")));
    let ready = marker.as_ref().filter(|doc| doc.is_object());
    let attended = ready.is_none()
        && crate::session::is_attended_for_stop(
            &watch.guard.join(format!("{sid}.attended.json")),
            caps.window,
            host.unix_time(),
        );
    if ready.is_none() && tokens.is_none_or(|n| n < handoff_at.min(hard)) {
        return Decision::new(Nothing, "", "", "");
    }
    let tokens = tokens.unwrap_or(0);
    let mut level = if tokens >= hard {
        "hard"
    } else if tokens >= handoff_at {
        "handoff"
    } else {
        ""
    };
    if attended {
        level = "";
    }
    let k = tokens / 1000;
    let kind = row["kind"].as_str().unwrap_or_default();
    if name_role != ROUTER && kind != "background" && (ready.is_none() || spec.is_none()) {
        let why = format!("not a local background session ({kind}) at ctx {k}k");
        return Decision::new(Skip, why, "", level);
    }
    if role_stopped(&watch.state, &role) {
        return Decision::new(Skip, "deliberate stop-role record", "", level);
    }
    let router = role_of(&role) == ROUTER;
    let Some(spec) = spec.filter(|s| !router || complete(s)) else {
        let action = if !level.is_empty() || attended {
            Alert
        } else {
            Nothing
        };
        let why = format!("ctx {k}k, no launch spec");
        return Decision::new(action, why, "no-launch-spec", level);
    };
    let children: Vec<&str> = spec["children"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|child| live_roles.contains(role_of(child)))
        .collect();
    if !children.is_empty() && ready.is_none() {
        let why = format!("live children {}", children.join(","));
        return Decision::new(Skip, why, "", level);
    }
    if ready.is_some_and(|doc| doc["handoff"].as_str().is_some_and(|s| !s.is_empty())) {
        return Decision::new(Action::Recycle, "ready handoff", "", level);
    }
    if router {
        let why = format!("router ctx {k}k, waiting for its handoff");
        return Decision::new(Nothing, why, "handoff-wait", level);
    }
    if attended {
        return Decision::new(Skip, "attended window active", "attended", "");
    }
    let waiting = || {
        let why = format!("ctx {k}k, waiting for the session's handoff");
        Decision::new(Nothing, why, "handoff-wait", level)
    };
    if tokens < hard {
        return waiting();
    }
    let warning = watch.guard.join(format!("{sid}.json"));
    let idle = host.idle_s(sid).map(|s| (s / 60.0) as u64);
    if let (Some(doc), Some(idle)) = (read_json(&warning), idle) {
        if doc["level"] == "hard"
            && idle >= IDLE_MIN
            && age_min(host.unix_time(), &warning, &doc) >= IDLE_MIN
        {
            let why = format!(
                "ctx {k}k, idle {idle}m after HARD-CAP, no fresh handoff (ready marker missing)"
            );
            return Decision::new(Alert, why, "idle-no-marker", level);
        }
    }
    waiting()
}

/// The age of a warning in whole minutes, by its own time or else its file time.
fn age_min(now: f64, path: &Path, doc: &Value) -> u64 {
    let ts = doc["ts"].as_f64().or_else(|| {
        let modified = fs::metadata(path).ok()?.modified().ok()?;
        let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(since.as_secs_f64())
    });
    ts.map_or(0, |ts| ((now - ts) / 60.0).max(0.0) as u64)
}
