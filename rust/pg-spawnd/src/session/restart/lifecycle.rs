//! Shared parts of the role lifecycle: roster reading, the one launch of a role from a
//! handoff, its confirmation (an assistant turn and a live agents row) and the role lock.
//! The successor step of `ready` and the boot resume both start a role through `start_role`.

use crate::session::role_of;
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::LazyLock,
};

/// What the lifecycle steps need from the machine; tests supply a scripted one.
pub trait Host {
    fn roster(&self) -> io::Result<Vec<Value>>;
    /// Whether a roster row is a running session (see `row_is_live`).
    fn live(&self, row: &Value) -> bool;
    /// Capture the live process identity for admission and any later roster gap.
    fn ready_process(&self, row: &Value) -> io::Result<Option<ReadyProcess>> {
        Ok(self.live(row).then_some(ReadyProcess::Unverified))
    }
    /// Job directories explicitly linked to this session by the daemon.
    fn ready_jobs(&self, _row: &Value) -> io::Result<Vec<String>> {
        Ok(Vec::new())
    }
    /// Run a command; (exit code, stdout).
    fn run(&self, argv: &[String]) -> io::Result<(i32, String)>;
    /// Run a command; (exit code, stdout, stderr). Defaults to `run` with no stderr.
    fn run_captured(&self, argv: &[String]) -> io::Result<(i32, String, String)> {
        self.run(argv).map(|(code, out)| (code, out, String::new()))
    }
    /// Whether the session's transcript holds an assistant turn.
    fn assistant_turn(&self, session_id: &str) -> bool;
    fn assistant_turn_for_job(&self, session_id: &str, _launch: Option<(&str, u64)>) -> bool {
        self.assistant_turn(session_id)
    }
    /// Admit a handoff against the current oversight inbox.
    /// Whether the owner typed into the session within `window_s` seconds.
    fn attended(&self, _session_id: &str, _window_s: u64) -> bool {
        false
    }
    fn handoff_check(&self) -> Result<(), String>;
    fn alert(&self, line: &str);
    fn now(&self) -> f64;
    fn wait(&self, seconds: f64);
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum ReadyProcess {
    Verified { pid: i64, start: String },
    Unverified,
}

pub struct Ctx {
    /// The routing state directory (launch specs, role locks, boot records).
    pub state: PathBuf,
    /// Program and leading arguments of the session launcher (`pg-spawnd session`).
    pub launcher: Vec<String>,
    /// Longest wait for a started session to show a turn and a live row.
    pub confirm_s: f64,
    pub step_s: f64,
    /// This machine's fleet host name; a role placed on another host is not ours to start.
    pub host: String,
    /// Transcript root for an explicit CLI ready handover.
    pub ready_config: Option<PathBuf>,
}

/// Whether a launch spec places the role on `local`: no host, or a host the placement code calls local.
pub fn spec_host_is_local(spec: &Value, local: &str) -> bool {
    let Some(name) = spec["host"].as_str().filter(|h| !h.is_empty()) else {
        return true;
    };
    crate::session::placement::name_is_local(local, name)
}

/// A launch confirmation that fails after this many seconds triggers the one retry.
pub const CONFIRM_S: f64 = 180.0;
/// One launch per role and handoff inside this window, as the watchdog keeps it.
const QUIET_S: f64 = 180.0;

static STARTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^fleet-launch: started ([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\s*$")
        .unwrap()
});

/// One definition of "this `claude agents --json` row is a live session" (the fleet's
/// `fleet_hosts.is_live_row`): an interactive row carries `status` and needs a live process;
/// a background row carries `state` only, and the daemon keeps its record after the worker
/// died, so it is live only when the daemon roster has a running worker for it. `workers` is
/// the daemon roster's worker map; `start_of` reads the start time of a process id.
pub fn row_is_live(row: &Value, workers: &Value, start_of: &dyn Fn(i64) -> Option<String>) -> bool {
    if row["status"].as_str().is_some_and(|s| !s.is_empty()) {
        return row["state"] != "done" && worker_is_live(row, workers, start_of);
    }
    if !matches!(row["state"].as_str(), Some("working" | "blocked")) {
        return false;
    }
    worker_is_live(row, workers, start_of)
}

/// Whether a session row has an identity and a liveness field.
pub(super) fn session_rows(rows: &[Value]) -> bool {
    let says = |row: &Value, keys: &[&str]| {
        keys.iter()
            .any(|key| row[*key].as_str().is_some_and(|s| !s.is_empty()))
    };
    rows.iter()
        .all(|row| says(row, &["sessionId", "id", "name"]) && says(row, &["status", "state"]))
}

/// Verify a session's process identity against the daemon roster or its interactive row.
pub(super) fn worker_is_live(
    row: &Value,
    workers: &Value,
    start_of: &dyn Fn(i64) -> Option<String>,
) -> bool {
    let worker = worker_for(row, workers);
    let process = match worker {
        Some(worker) => worker,
        None if row["status"]
            .as_str()
            .is_some_and(|status| !status.is_empty()) =>
        {
            row
        }
        None => return false,
    };
    let Some(pid) = process["pid"].as_i64().filter(|pid| *pid > 0) else {
        return false;
    };
    match (start_of(pid), process["procStart"].as_str()) {
        (None, _) => false,
        (Some(_), None | Some("")) => true,
        (Some(found), Some(recorded)) => found == recorded,
    }
}

pub(super) fn worker_for<'a>(row: &Value, workers: &'a Value) -> Option<&'a Value> {
    let by_id = row["id"].as_str().and_then(|id| workers.get(id));
    by_id.or_else(|| {
        let sid = row["sessionId"].as_str()?;
        workers
            .as_object()?
            .values()
            .find(|w| w["sessionId"] == sid)
    })
}

/// Whether `row` belongs to `role`: by its counter name (a resumed or renamed session keeps
/// the `<role>-NNNN` prefix) or as the session the role's launch record names.
pub fn in_role(row: &Value, role: &str, record_session: Option<&str>) -> bool {
    row_role(row) == role
        || counter_of(row, role).is_some()
        || record_session.is_some_and(|sid| sid == session_id(row))
}

/// The counter of a row named `<role>-NNNN`: four or more digits that end the name or are
/// followed by whitespace (`routing-0001-worker-0009` is not a session of `routing`).
pub fn counter_of(row: &Value, role: &str) -> Option<u64> {
    let rest = row["name"]
        .as_str()?
        .strip_prefix(role)?
        .strip_prefix('-')?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let after = rest[digits..].chars().next();
    (digits >= 4 && after.is_none_or(char::is_whitespace))
        .then(|| rest[..digits].parse().ok())
        .flatten()
}

/// A live session of the role other than `except`, which a launch must not start beside.
pub fn other_live<'a>(
    host: &dyn Host,
    rows: &'a [Value],
    state: &Path,
    role: &str,
    except: &str,
) -> Option<&'a Value> {
    let record = launch_spec(state, role).and_then(|s| s["session_id"].as_str().map(str::to_owned));
    rows.iter()
        .find(|r| session_id(r) != except && in_role(r, role, record.as_deref()) && host.live(r))
}

pub fn session_id(row: &Value) -> &str {
    row["sessionId"].as_str().unwrap_or_default()
}

pub fn started_at(row: &Value) -> f64 {
    row["startedAt"].as_f64().unwrap_or(0.0)
}

/// The role of a roster row: the name before its `-NNNN` counter (a resumed or renamed
/// session keeps it as a prefix), else the role whose launch record names the session.
pub fn own_role(state: &Path, row: &Value) -> String {
    static COUNTED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.+?)-\d{4,}(?:\s|$)").unwrap());
    let name = row["name"].as_str().unwrap_or_default();
    if let Some(m) = COUNTED.captures(name) {
        return m[1].to_owned();
    }
    let sid = session_id(row);
    let named = fs::read_dir(state.join("launch")).ok().and_then(|dir| {
        dir.flatten().find_map(|entry| {
            let path = entry.path();
            let file = path.file_name()?.to_str()?;
            let stem = file
                .strip_suffix(".json")
                .filter(|s| !s.ends_with(".pending"))?;
            (!sid.is_empty() && read_json(&path)?["session_id"] == sid).then(|| stem.to_owned())
        })
    });
    named.unwrap_or_else(|| row_role(row).to_owned())
}

pub fn row_role(row: &Value) -> &str {
    role_of(row["name"].as_str().unwrap_or_default())
}

pub fn sha256_of(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub fn write_json(path: &Path, doc: &Value) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec(doc)?)?;
    fs::rename(&tmp, path)
}

/// Publish the role record for a confirmed launch before completing its handover.
pub(super) fn promote_pending(
    state: &Path,
    role: &str,
    id: &str,
    ready: bool,
) -> Result<(), String> {
    let launch = state.join("launch");
    let pending = launch.join(format!("{role}.pending.json"));
    let mut doc = read_json(&pending)
        .filter(Value::is_object)
        .ok_or("launch record promotion: pending record missing or unreadable")?;
    if doc["session_id"] != id
        && (ready
            || doc["session_id"]
                .as_str()
                .is_some_and(|saved| !saved.is_empty()))
    {
        return Err("launch record promotion: pending record names a different session".into());
    }
    doc["session_id"] = json!(id);
    write_json(&launch.join(format!("{role}.json")), &doc)
        .map_err(|error| format!("launch record promotion: {error}"))?;
    let _ = fs::remove_file(&pending);
    if ready {
        binding::commit(state, role, id)?;
    }
    Ok(())
}

/// The launch spec of a role when it names a model, an effort and a prompt file.
pub fn launch_spec(state: &Path, role: &str) -> Option<Value> {
    let spec =
        crate::session::policy::load_newest(&state.join("launch").join(format!("{role}.json")))?;
    ["model", "effort", "prompt_file"]
        .iter()
        .all(|key| spec[key].as_str().is_some_and(|s| !s.is_empty()))
        .then_some(spec)
}

pub fn role_stopped(state: &Path, role: &str) -> bool {
    state
        .join("stopped-roles")
        .join(format!("{role}.json"))
        .exists()
}

/// Holds the role lock the watchdog uses, so only one launcher acts on a role at a time.
pub struct RoleLock(#[allow(dead_code)] fs::File);

#[derive(Debug)]
pub enum LockError {
    /// Another launcher holds the lock.
    Busy,
    /// The lock file could not be opened or locked.
    Io(String),
}

/// Takes the role lock. A lock held by another launcher is retried for a short while first:
/// a forked child of this process can carry a just-released lock a moment longer.
pub fn lock_role(state: &Path, role: &str) -> Result<RoleLock, LockError> {
    let io = |e: io::Error| LockError::Io(e.to_string());
    let dir = state.join("role-locks");
    fs::create_dir_all(&dir).map_err(io)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(format!("{role}.lock")))
        .map_err(io)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        for attempt in 0..20 {
            // SAFETY: the descriptor is owned by `file` for the whole call.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                break;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::WouldBlock {
                return Err(io(error));
            }
            if attempt == 19 {
                return Err(LockError::Busy);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    Ok(RoleLock(file))
}

/// Claims the role's launch stamp (the watchdog's `<role>.last.json`): None when this
/// handoff was launched from a moment ago, else the stamp is written.
pub fn claim_stamp(state: &Path, role: &str, handoff: &Path, now: f64) -> Result<(), String> {
    let path = state.join("role-locks").join(format!("{role}.last.json"));
    if let Some(last) = read_json(&path) {
        let age = now - last["ts"].as_f64().unwrap_or(f64::NEG_INFINITY);
        if last["handoff"].as_str() == handoff.to_str() && (0.0..QUIET_S).contains(&age) {
            return Err(format!(
                "role launched from this handoff {age:.0} s ago; no second launch"
            ));
        }
    }
    let doc = json!({"handoff": handoff, "ts": now, "name": role});
    write_json(&path, &doc).map_err(|e| format!("role launch stamp unwritable: {e}; no launch"))
}

pub fn release_stamp(state: &Path, role: &str) {
    let _ = fs::remove_file(state.join("role-locks").join(format!("{role}.last.json")));
}

/// Stops a session: `claude stop` takes the short job id, the first eight characters.
pub fn stop(host: &dyn Host, session_id: &str) {
    let short: String = session_id.chars().take(8).collect();
    let _ = host.run(&["claude".to_owned(), "stop".to_owned(), short]);
}

/// Stops a session and proves it: true only once it is no longer a live roster row within a
/// short wait. `claude stop` ends daemon background jobs only, so an interactive session
/// stays and the caller reports it.
pub fn stop_verified(host: &dyn Host, session_id: &str) -> bool {
    stop_job_verified(host, session_id, session_id)
}

pub(super) fn stop_job_verified(host: &dyn Host, session_id: &str, job: &str) -> bool {
    stop(host, job);
    let deadline = host.now() + STOP_WAIT_S;
    loop {
        match host.roster() {
            Ok(rows) => {
                if !rows
                    .iter()
                    .any(|r| self::session_id(r) == session_id && host.live(r))
                {
                    return true;
                }
            }
            Err(_) => return false,
        }
        if host.now() >= deadline {
            return false;
        }
        host.wait(1.0);
    }
}

/// Longest wait for a stopped session to leave the roster.
const STOP_WAIT_S: f64 = 5.0;

#[path = "lifecycle_binding.rs"]
mod binding;
#[path = "lifecycle_confirmation.rs"]
pub(super) mod confirmation;
#[path = "lifecycle_ready_exit.rs"]
mod ready_exit;
#[path = "lifecycle_start.rs"]
mod start;
pub(super) use ready_exit::{exit_verified, outgoing_job, outgoing_process, retire_ready};
#[cfg(test)]
pub(super) use start::launch;
pub(super) use start::{start_role, Admit};
