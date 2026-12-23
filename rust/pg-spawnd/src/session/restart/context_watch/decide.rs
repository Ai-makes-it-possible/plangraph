//! What the pass does with one session: the decision table of the context watchdog. It
//! reads files only; nothing here launches, stops or writes.

use super::{Watch, WatchHost};
use crate::session::{
    paths::resolve,
    policy,
    restart::lifecycle::{read_json, role_stopped, session_id, sha256_of},
    role_of,
};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// The role that relaunches like every other one but has its own card and kind rules.
const ROUTER: &str = "routing";
const CARD_MAX_LINES: usize = 40;
/// A session idle this long after a hard-cap warning of this age is reported.
const IDLE_MIN: u64 = 30;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Action {
    Nothing,
    Skip,
    Alert,
    Recycle,
}

/// One decision: what to do, the words for people and a code that picks the alert hint.
#[derive(Debug)]
pub(super) struct Decision {
    pub action: Action,
    pub why: String,
    pub handoff: Option<PathBuf>,
    pub reason: &'static str,
    /// The cap this context fill reached: "hard", "handoff" or "".
    pub level: &'static str,
}

impl Decision {
    /// A decision without a handoff.
    fn new(
        action: Action,
        why: impl Into<String>,
        reason: &'static str,
        level: &'static str,
    ) -> Self {
        Self {
            action,
            why: why.into(),
            handoff: None,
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

/// A launch record that can start a session again.
pub(super) fn complete(spec: &Value) -> bool {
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

/// The ready marker of a session.
fn marker(guard: &Path, sid: &str) -> Option<Value> {
    read_json(&guard.join(format!("{sid}.ready.json"))).filter(Value::is_object)
}

/// When the session was launched, as the later of its record and its roster start.
fn launched_at(spec: Option<&Value>, row: &Value) -> Option<f64> {
    [
        spec.and_then(|s| s["ts"].as_f64()),
        row["startedAt"].as_f64().map(|ms| ms / 1000.0),
    ]
    .into_iter()
    .flatten()
    .filter(|t| t.is_finite())
    .reduce(f64::max)
}

/// None when the marker names a fresh handoff and card pair, else the reason it is refused.
fn pair_problem(host: &dyn WatchHost, ready: &Value, launched: Option<f64>) -> Option<String> {
    let Some(launched) = launched else {
        return Some("launch time unknown".into());
    };
    let Some(ts) = ready["ts"].as_f64().filter(|t| t.is_finite()) else {
        return Some("ready marker time unknown".into());
    };
    if ts < launched {
        return Some("ready marker older than launch (ignored)".into());
    }
    for key in [
        "handoff",
        "cwd",
        "card",
        "handoff_snapshot",
        "card_snapshot",
    ] {
        if ready.get(key).is_some_and(|v| !v.is_string()) {
            return Some(format!("ready marker {key} must be a string"));
        }
    }
    let text = |key: &str| ready[key].as_str().filter(|s| !s.is_empty());
    let base = PathBuf::from(text("cwd").unwrap_or("/"));
    let absolute = |s: &str| base.join(s);
    let mut handoff = absolute(text("handoff")?);
    let mut card = text("card").map_or_else(|| handoff.with_extension("card.md"), absolute);
    // A marker with a snapshot pair is judged on the pair as it was at ready.
    for (key, snapshot) in [("handoff", "handoff_snapshot"), ("card", "card_snapshot")] {
        let Some(path) = text(snapshot) else {
            continue;
        };
        if ready.get(format!("{key}_sha256")).is_none() {
            return Some(format!("{key} snapshot has no {key}_sha256: rerun ready"));
        }
        *(if key == "handoff" {
            &mut handoff
        } else {
            &mut card
        }) = absolute(path);
    }
    if fs::metadata(&handoff).map_or(true, |m| !m.is_file()) {
        return Some(if text("handoff_snapshot").is_some() {
            "handoff snapshot missing/unreadable".into()
        } else {
            "handoff missing/unreadable".into()
        });
    }
    let Ok(body) = fs::read(&card) else {
        return Some(format!("no card ({})", card.display()));
    };
    for (key, path) in [("handoff", &handoff), ("card", &card)] {
        let recorded = ready.get(format!("{key}_sha256"));
        if recorded.is_some_and(|want| sha256_of(path).as_deref() != want.as_str()) {
            return Some("edited after ready: rerun ready".into());
        }
    }
    let lines = String::from_utf8_lossy(&body);
    if lines.lines().all(|line| line.trim().is_empty()) {
        return Some(format!("card empty ({})", card.display()));
    }
    let count = lines.lines().count();
    if count > CARD_MAX_LINES {
        return Some(format!(
            "card has {count} lines > {CARD_MAX_LINES} ({})",
            card.display()
        ));
    }
    host.card_problem(&card)
        .map(|why| format!("card format: {why} ({})", card.display()))
}

/// The router's card when its ready marker names none: its standing card, the one with the
/// lowest number among `routing-<number>.card.md` in the status directory. Without one it is
/// the directory itself, which the pair check refuses as no card.
fn router_card(router: &Path) -> PathBuf {
    let status = router.join("status");
    fs::read_dir(&status)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let number = name
                .strip_prefix(ROUTER)?
                .strip_prefix('-')?
                .strip_suffix(".card.md")?;
            Some((number.parse::<u64>().ok()?, name))
        })
        .min()
        .map_or_else(|| status.clone(), |(_, name)| status.join(name))
}

/// The handoff a recycle starts from: the snapshot when the marker names one.
fn ready_handoff(ready: &Value) -> Option<PathBuf> {
    ["handoff_snapshot", "handoff"]
        .iter()
        .find_map(|key| ready[*key].as_str().filter(|s| !s.is_empty()))
        .map(|path| resolve(&Path::new(ready["cwd"].as_str().unwrap_or("/")).join(path)))
}

/// Decide one session of this computer. `live_roles` are the roles with a session anywhere.
pub(super) fn decide(
    host: &dyn WatchHost,
    watch: &Watch<'_>,
    row: &Value,
    live_roles: &BTreeSet<String>,
) -> Decision {
    use Action::{Alert, Nothing, Recycle, Skip};
    let sid = session_id(row);
    let name_role = role_of(row["name"].as_str().unwrap_or_default());
    let caps = policy::select_caps(watch.policy.as_ref(), name_role, None);
    let (handoff_at, hard) = (caps.caps.handoff, caps.caps.hard);
    let tokens = host.context_tokens(sid);
    let ready = marker(&watch.guard, sid);
    let attended = ready.is_none()
        && crate::session::is_attended_for_stop(
            &watch.guard.join(format!("{sid}.attended.json")),
            caps.window,
            host.now(),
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
    let (role, spec) = spec_for(&watch.ctx.state, row);
    if name_role != ROUTER && kind != "background" && (ready.is_none() || spec.is_none()) {
        let why = format!("not a local background session ({kind}) at ctx {k}k");
        return Decision::new(Skip, why, "", level);
    }
    if role_stopped(&watch.ctx.state, &role) {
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
    if let Some(mut ready) = ready.filter(|r| r["handoff"].as_str().is_some_and(|s| !s.is_empty()))
    {
        let handoff = ready_handoff(&ready);
        if router && ready["card"].as_str().is_none_or(str::is_empty) {
            ready["card"] = serde_json::json!(router_card(&watch.router));
        }
        if let Some(problem) = pair_problem(host, &ready, launched_at(Some(&spec), row)) {
            let reason = if router {
                "router-pair-problem"
            } else {
                "pair-problem"
            };
            return Decision::new(Alert, problem, reason, level);
        }
        let who = if router { "router " } else { "" };
        let why = format!("{who}ctx {k}k, ready marker + fresh handoff/card");
        let mut decision = Decision::new(Recycle, why, "", level);
        decision.handoff = handoff;
        return decision;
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
            && age_min(host.now(), &warning, &doc) >= IDLE_MIN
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
