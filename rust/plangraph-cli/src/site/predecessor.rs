//! What `resume-digest` needs to know about the predecessor of a role: where its records and
//! handoff are, when its card was written and whether it still runs on this computer.

use chrono::NaiveDateTime;
use pg_worker_core::{host_command, session_live};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
    time::Duration,
};

/// The longest wait for the session listing.
const LIST_TIMEOUT: Duration = Duration::from_secs(30);

/// A card's header line: `# <role> card · <session-name> · <YYYY-MM-DDTHH:MMZ>`.
static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^# (?P<role>[^<>·]*?[^<>·\s][^<>·]*?) card · (?P<session>[^<>·]*?[^<>·\s][^<>·]*?) · (?P<ts>[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}Z)$",
    )
    .expect("static pattern")
});

/// Where the fleet state of this computer is, and which session asks.
pub(crate) struct Places {
    pub home: PathBuf,
    pub routing: PathBuf,
    pub claude: PathBuf,
    pub session_id: Option<String>,
}

impl Places {
    pub(crate) fn from_env(home: &Path) -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let dir = |name: &str, fallback: PathBuf| var(name).map_or(fallback, PathBuf::from);
        Self {
            home: home.to_path_buf(),
            routing: dir("ROUTING_STATE_DIR", home.join(".local/state/routing")),
            claude: dir("CLAUDE_CONFIG_DIR", home.join(".claude")),
            session_id: var("CLAUDE_CODE_SESSION_ID").and_then(|id| id.into_string().ok()),
        }
    }
}

/// The handoff the role's newest launch record names, ordered as the restart orders them.
pub(super) fn handoff_of(routing: &Path, home: &Path, role: &str) -> Option<PathBuf> {
    let record = session_live::newest_launch_record(
        &routing.join("launch").join(format!("{role}.json")),
        &|path| serde_json::from_slice::<Value>(&fs::read(path).ok()?).ok(),
    )?;
    let handoff = record["handoff"].as_str().filter(|h| !h.is_empty())?;
    Some(match handoff.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => Path::new(record["cwd"].as_str().unwrap_or(".")).join(handoff),
    })
}

/// `handoff` without the mark of a ready snapshot.
pub(super) fn original_of(handoff: &Path) -> PathBuf {
    let stem = handoff.file_stem().unwrap_or_default().to_string_lossy();
    let stem = stem.strip_suffix(".ready-snapshot").unwrap_or(&stem);
    handoff.with_file_name(format!("{stem}.md"))
}

/// The role, session and time of a card's header line, when it has the fixed form.
pub(crate) fn card_header(text: &str) -> Option<(&str, &str, NaiveDateTime)> {
    let found = HEADER.captures(text.lines().next()?.trim_end())?;
    let time = NaiveDateTime::parse_from_str(found.name("ts")?.as_str(), "%Y-%m-%dT%H:%MZ").ok()?;
    let part = |name: &str| found.name(name).map(|m| m.as_str().trim());
    Some((part("role")?, part("session")?, time))
}

/// The time in a card's header line, when it has the fixed form.
pub(super) fn card_stamp(text: &str) -> Option<NaiveDateTime> {
    card_header(text).map(|(_, _, time)| time)
}

/// The worker map of a daemon roster; None when the text is not a roster. A computer without
/// one (`text` empty) runs no daemon.
fn workers_of(text: &str) -> Option<Value> {
    if text.trim().is_empty() {
        return Some(Value::Object(Default::default()));
    }
    serde_json::from_str::<Value>(text.trim())
        .ok()?
        .get_mut("workers")
        .filter(|workers| workers.is_object())
        .map(Value::take)
}

/// The start time of a process that still runs.
fn running_start(pid: i64) -> Option<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    session_live::start_time_of(&stat).filter(|_| !session_live::exited_stat(&stat))
}

/// This computer's session list with the daemon roster that proves it.
pub(crate) struct Listing {
    rows: Vec<Value>,
    workers: Value,
}

impl Listing {
    /// None when the list cannot be read or the roster that proves it cannot be read.
    pub(crate) fn read(claude: &Path) -> Option<Self> {
        let listed = host_command::capture(
            Command::new("claude").args(["agents", "--json"]),
            LIST_TIMEOUT,
        )
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<Vec<Value>>(&output.stdout).ok())?;
        let roster = std::env::var_os("CLAUDE_DAEMON_ROSTER")
            .map_or_else(|| claude.join("daemon/roster.json"), PathBuf::from);
        let workers = match fs::read_to_string(roster) {
            Ok(text) => workers_of(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => workers_of(""),
            Err(_) => None,
        }?;
        Some(Self {
            rows: listed,
            workers,
        })
    }

    /// Whether the session of that name or id is shown as running.
    pub(crate) fn running(&self, name: &str, session_id: Option<&str>) -> bool {
        let Some(row) = self.rows.iter().find(|row| {
            row["name"].as_str().is_some_and(|found| {
                found
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            }) || session_id.is_some_and(|id| row["sessionId"] == id)
        }) else {
            return false;
        };
        if !cfg!(target_os = "linux") {
            return !matches!(row["state"].as_str(), Some("done" | "stopped" | "exited"));
        }
        let started: HashMap<i64, String> = self
            .workers
            .as_object()
            .into_iter()
            .flat_map(|map| map.values())
            .chain([row])
            .filter_map(|entry| entry["pid"].as_i64())
            .filter_map(|pid| running_start(pid).map(|start| (pid, start)))
            .collect();
        session_live::row_is_live(row, &self.workers, &|pid| started.get(&pid).cloned())
    }
}

/// Whether this computer's session list shows the session as running; false when it cannot be
/// listed or the roster that proves it cannot be read.
pub(super) fn session_running(places: &Places, name: &str, session_id: Option<&str>) -> bool {
    Listing::read(&places.claude).is_some_and(|listing| listing.running(name, session_id))
}
