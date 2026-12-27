//! Writer sessions the fleet launcher started (hand lanes), seen as feeder runs so a hand lane
//! and a feeder run never overlap: each counts toward its host's writers and holds its items.
//! A session the spawner already lists as a run (the launcher registers one under the same
//! `run_id`) is that run's business; only sessions the spawner does not list are added here.
use super::deadline::{check_source, source_deadline, SourceExpired};
use super::{Env, Value};
use pg_worker_core::host_command;
use pg_worker_core::writer_start::writer_role;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

/// `run_id` prefix of a lane run: lets decoding tell a lane from a spawner run.
pub(super) const LANE_RUN_PREFIX: &str = "lane:";
/// A job state file this old no longer proves its session is alive; the Claude roster decides.
pub(super) const STATE_FRESH: Duration = Duration::from_secs(6 * 3600);
const ROSTER_TIMEOUT: Duration = Duration::from_secs(5);

/// The launcher's session records, `$ROUTING_STATE_DIR/launch/sessions` like the launcher itself.
pub(super) fn sessions_dir(home: &Path, env: &Env) -> PathBuf {
    env.get("ROUTING_STATE_DIR")
        .filter(|d| !d.is_empty())
        .map_or_else(|| home.join(".local/state/routing"), PathBuf::from)
        .join("launch/sessions")
}

/// The Claude job directories, under `$CLAUDE_CONFIG_DIR` when set.
pub(super) fn jobs_dir(home: &Path, env: &Env) -> PathBuf {
    pg_session_resume::system::claude_config_dir(home, env.get("CLAUDE_CONFIG_DIR").map(Path::new))
        .join("jobs")
}

/// What `claude agents --json --all` lists, or `None` when the roster cannot be read.
pub(super) fn claude_roster(env: &Env) -> Result<Option<Vec<Value>>, SourceExpired> {
    check_source()?;
    let mut command = Command::new("claude");
    for key in ["PATH", "CLAUDE_CONFIG_DIR"] {
        if let Some(value) = env.get(key) {
            command.env(key, value);
        }
    }
    let rows = roster_of(command.args(["agents", "--json", "--all"]));
    check_source()?;
    Ok(rows)
}

/// The roster `cmd` prints, read through the bounded host-command capture (output goes to a
/// file, so a roster larger than a pipe buffer cannot stall the child).
fn roster_of(cmd: &mut Command) -> Option<Vec<Value>> {
    let out = host_command::output_before(cmd, ROSTER_TIMEOUT, source_deadline()).ok()?;
    serde_json::from_slice(&out).ok()
}

/// The all-sessions roster includes terminal jobs.
fn live_roster_state(state: &str) -> bool {
    !matches!(state, "done" | "stopped" | "failed" | "")
}

/// A whole token that is a plan item key (`plangraph:` and the spawner's id characters), never a
/// prefix of other text.
fn is_item_key(token: &str) -> bool {
    token.strip_prefix("plangraph:").is_some_and(|id| {
        !id.is_empty()
            && id.len() <= 180
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
    })
}

/// The plan item keys a lane card names (the card may be a lane name, a key or both).
pub(super) fn item_keys(card: &str) -> Vec<&str> {
    let mut seen = BTreeSet::new();
    card.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| is_item_key(t) && seen.insert(*t))
        .collect()
}

/// A Linux PID may exist even when procfs hides it from the feeder's user.
#[cfg(target_os = "linux")]
pub(super) fn pid_alive(pid: u64) -> bool {
    pid_alive_in(pid, Path::new("/proc"))
}

/// Use the kernel's PID probe even if this procfs view has no entry for the process.
/// The feeder already knows its own process is alive.
#[cfg(target_os = "linux")]
fn pid_alive_in(pid: u64, proc_root: &Path) -> bool {
    u32::try_from(pid).is_ok_and(|pid| {
        pid == std::process::id()
            || crate::wait_pid::unix_pid_alive(pid, None, proc_root).unwrap_or(true)
    })
}

/// Other platforms use the session roster and job record for liveness.
#[cfg(not(target_os = "linux"))]
pub(super) fn pid_alive(_: u64) -> bool {
    false
}

/// The item scope of a launcher session comes from its admission or its legacy card label.
fn session_item_keys(record: &Value) -> Option<Vec<&str>> {
    if record["batch_admitted"] == true {
        return record["item_keys"]
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect();
    }
    record["card"].as_str().map(item_keys)
}

/// The writer session's known item scope and whether it came from batch admission.
pub(super) struct LaneCard {
    keys: Vec<String>,
    admitted: bool,
}

/// Index each writer session's item scope by its registered spawner run ID.
pub(super) fn lane_cards(sessions: &Path) -> BTreeMap<String, LaneCard> {
    let Ok(entries) = fs::read_dir(sessions) else {
        return BTreeMap::new();
    };
    entries
        .flatten()
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(is_writer_session)
        .filter_map(|r| {
            let id = r["run_id"].as_str().filter(|id| !id.is_empty())?;
            let admitted = r["batch_admitted"] == true;
            let keys = session_item_keys(&r).or_else(|| admitted.then(Vec::new))?;
            let keys = keys.into_iter().map(str::to_owned).collect();
            Some((id.to_owned(), LaneCard { keys, admitted }))
        })
        .collect()
}

/// Use the launcher's writer roles and its typed batch admission flag.
fn is_writer_session(record: &Value) -> bool {
    record["batch_admitted"] == true
        || record["name"]
            .as_str()
            .and_then(|role| role.rsplit('-').next())
            .and_then(writer_role)
            .is_some()
}

/// Carry admitted scope onto listed runs and resolve older lane labels.
pub(super) fn mark_lane_cards(data: &mut Value, cards: &BTreeMap<String, LaneCard>) {
    for row in data["runs"].as_array_mut().into_iter().flatten() {
        let Some(card) = row["run_id"].as_str().and_then(|id| cards.get(id)) else {
            continue;
        };
        if card.admitted {
            let mut seen = BTreeSet::new();
            let keys = row["item_keys"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .chain(card.keys.iter().map(String::as_str))
                .filter(|key| seen.insert(*key));
            row["item_keys"] = json!(keys.collect::<Vec<_>>());
            row["batch_admitted"] = json!(true);
            row["role"] = json!("implement");
            row["lane_card"] = json!(false);
            continue;
        }
        if has_fleet_admission(row)
            || is_fleet_row(row)
                && row["item_keys"]
                    .as_array()
                    .is_some_and(|keys| !keys.is_empty())
        {
            continue;
        }
        row["item_key"] = json!(card.keys.first().map_or("", String::as_str));
        row["item_keys"] = json!(card.keys.iter().skip(1).collect::<Vec<_>>());
        row["lane_card"] = json!(true);
    }
}

/// Identify a registered fleet batch or an admission carried by its compact projection.
pub(super) fn has_fleet_admission(row: &Value) -> bool {
    row["batch_admitted"] == true || is_fleet_row(row) && row["admitted_base"].is_string()
}

/// Identify a fleet session row across the supported listing formats.
pub(super) fn is_fleet_row(row: &Value) -> bool {
    row["run_kind"] == "fleet-session"
        || row["card"]["run_kind"] == "fleet-session"
        || row["batch_admitted"] == true
}

/// Where the lane evidence comes from; the roster and pid probes are injected for tests.
pub(super) struct Evidence<'a> {
    pub sessions: &'a Path,
    pub jobs: &'a Path,
    pub now: SystemTime,
    /// Run ids the spawner lists already (any status): those sessions are not read again.
    pub listed: &'a BTreeSet<String>,
    pub roster: &'a dyn Fn() -> Option<Vec<Value>>,
    pub pid_alive: &'a dyn Fn(u64) -> bool,
    /// How old a `working` job state file may be and still prove its session alive.
    pub state_fresh: Duration,
}

/// A fresh working job file, a live roster entry or a live PID is sufficient evidence.
/// The spawner run ID is the same when both sources list the session.
pub(super) fn live_lane_runs(ev: &Evidence) -> Vec<Value> {
    let Ok(entries) = fs::read_dir(ev.sessions) else {
        return vec![];
    };
    let mut roster: Option<Option<Vec<Value>>> = None;
    let mut seen = ev.listed.clone();
    let mut rows = vec![];
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(record) = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        else {
            continue;
        };
        let (Some(name), Some(host)) = (
            record["session_name"].as_str(),
            record["host"].as_str().filter(|h| !h.is_empty()),
        ) else {
            continue;
        };
        let id = record["run_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map_or_else(|| format!("{LANE_RUN_PREFIX}{name}"), str::to_owned);
        if !is_writer_session(&record) || seen.contains(&id) {
            continue;
        }
        let job = record["job_id"]
            .as_str()
            .filter(|j| !j.is_empty() && !j.contains(['/', '.']));
        let state_file = job.map(|j| ev.jobs.join(j).join("state.json"));
        let state = state_file
            .as_ref()
            .and_then(|f| fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|s| s["state"].as_str().map(str::to_owned));
        let fresh = state.as_deref() == Some("working")
            && state_file
                .as_ref()
                .and_then(|f| fs::metadata(f).ok())
                .and_then(|m| m.modified().ok())
                .and_then(|at| ev.now.duration_since(at).ok())
                .is_some_and(|age| age <= ev.state_fresh);
        let live = fresh
            || record["pid"]
                .as_u64()
                .is_some_and(|pid| (ev.pid_alive)(pid))
            || record["session_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .is_some_and(|sid| {
                    roster
                        .get_or_insert_with(|| (ev.roster)())
                        .as_ref()
                        .is_some_and(|agents| {
                            agents.iter().any(|agent| {
                                agent["sessionId"].as_str() == Some(sid)
                                    && agent["state"].as_str().is_none_or(live_roster_state)
                            })
                        })
                });
        if !live {
            continue;
        }
        let keys = session_item_keys(&record).unwrap_or_default();
        seen.insert(id.clone());
        rows.push(json!({
            "run_id": id, "host": host, "status": "running",
            "role": "writer", "started": record["ts"].as_f64(), "lane_card": true,
            "item_key": keys.first().copied().unwrap_or(""),
            "item_keys": keys.iter().skip(1).collect::<Vec<_>>(),
        }));
    }
    rows.sort_by(|a, b| a["run_id"].as_str().cmp(&b["run_id"].as_str()));
    rows
}

#[cfg(test)]
mod tests;
