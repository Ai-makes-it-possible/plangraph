//! The allowlisted session summary carried by the fleet inventory.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
#[path = "harness_inbox.rs"]
mod inbox;
pub use inbox::{Inbox, Observation};

/// Token counters retain the categories reported by each harness.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Tokens {
    pub input: u64,
    pub cached_input: u64,
    pub cache_creation: u64,
    pub output: u64,
    pub reasoning: u64,
    pub total: u64,
}

impl Tokens {
    /// Add independent usage categories without wrapping a cumulative counter.
    pub fn plus(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_add(other.input),
            cached_input: self.cached_input.saturating_add(other.cached_input),
            cache_creation: self.cache_creation.saturating_add(other.cache_creation),
            output: self.output.saturating_add(other.output),
            reasoning: self.reasoning.saturating_add(other.reasoning),
            total: self.total.saturating_add(other.total),
        }
    }
}

/// Identifiers and measurements only, with no local transcript or checkout path.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Session {
    pub id: String,
    pub started: Option<i64>,
    pub last: Option<i64>,
    pub ended: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude: bool,
    pub repository: Option<String>,
    #[serde(default)]
    pub skipped_lines: u64,
    pub model: Option<String>,
    pub branch: Option<String>,
    pub item: Option<String>,
    pub role: Option<String>,
    /// A record-backed role, ordered by its run timestamp in Unix milliseconds when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_at: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub writer_seen: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scan_pending: bool,
    pub tokens: Option<Tokens>,
}

impl Session {
    /// Return the final sign once a fully read session has reached its end or gone idle.
    pub fn closed_at(&self, now: i64) -> Option<i64> {
        let last = self.last.filter(|last| (0..=now).contains(last))?;
        (!self.scan_pending && (self.ended == Some(last) || now - last >= super::HOUR))
            .then_some(last)
    }

    /// Order copies by transcript evidence before considering delivery metadata.
    pub fn evidence(&self) -> (Option<i64>, Option<u64>, bool) {
        (
            self.last,
            self.tokens.map(|tokens| tokens.total),
            !self.scan_pending,
        )
    }
}

pub const MAX_RECORDS: usize = 256;
pub const INVENTORY: &str = ".local/state/plangraph/agents-view.json";
pub const INBOX: &str = ".local/state/plangraph/agents-harness-inbox.json";
pub const RETAIN: i64 = 7 * super::DAY;
pub const SOURCE: &str = "harness_sessions";

/// Coverage of one host's latest scan and bounded delivery.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Coverage {
    pub complete: bool,
    pub skipped_lines: u64,
    pub scan_errors: u64,
    pub backlog: usize,
    pub reason: Option<String>,
}

/// One bounded reply from a host to its collector.
#[derive(Debug, Default, Deserialize, Serialize)]
pub struct Page {
    pub records: Vec<Session>,
    #[serde(flatten)]
    pub coverage: Coverage,
}

impl Page {
    /// Read only valid and bounded rows, counting rejected upstream entries.
    pub fn read(value: &Value) -> Option<Self> {
        let mut coverage = Coverage::deserialize(value).ok()?;
        let supplied = value["records"].as_array()?;
        let records: Vec<_> = supplied
            .iter()
            .take(MAX_RECORDS)
            .filter_map(project)
            .collect();
        let rejected = supplied.len() - records.len();
        coverage.scan_errors = coverage.scan_errors.saturating_add(rejected as u64);
        coverage.complete &= rejected == 0
            && coverage.skipped_lines == 0
            && coverage.scan_errors == 0
            && coverage.backlog == 0;
        coverage.reason = coverage.reason.filter(|reason| {
            matches!(
                reason.as_str(),
                "missing"
                    | "denied"
                    | "invalid"
                    | "timeout"
                    | "unreadable"
                    | "scan_incomplete"
                    | "checkpoint_unavailable"
                    | "checkpoint_rebuilt"
                    | "checkpoint_limit"
                    | "roles_unavailable"
            )
        });
        Some(Self { records, coverage })
    }
}

/// Prefer cumulative usage and preserve measurements when later metadata lacks usage.
pub fn best_tokens(latest: Option<Tokens>, previous: Option<Tokens>) -> Option<Tokens> {
    if latest.map(|tokens| tokens.total) >= previous.map(|tokens| tokens.total) {
        latest
    } else {
        previous
    }
}

/// Decode the task lifecycle events shared by Codex rollout readers.
pub fn codex_turn_marker(value: &Value) -> Option<bool> {
    let kind = if value["type"] == "event_msg" {
        value["payload"]["type"].as_str()?
    } else {
        value["type"].as_str()?
    };
    match kind {
        "task_started" | "turn_started" | "turn.started" => Some(true),
        "task_complete" | "turn_completed" | "turn.completed" | "turn_aborted" | "task_aborted" => {
            Some(false)
        }
        _ => None,
    }
}

/// Join harness and native run records without publishing raw session identifiers.
pub fn session_tag(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))[..16].to_owned()
}

/// Match a hosted checkout to a configured forge repository without exporting its URL.
pub fn repository_tag(host: &str, name: &str) -> Option<String> {
    let (owner, repo) = name.split_once('/')?;
    [owner, repo]
        .into_iter()
        .all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
        .then(|| {
            session_tag(&format!(
                "{}:{}",
                host.to_ascii_lowercase(),
                name.to_ascii_lowercase()
            ))
        })
}

/// Only a known writing role counts toward writer telemetry.
pub fn writer_role(role: &str) -> bool {
    matches!(role, "implement" | "fix" | "writer")
}

/// Accept provider-prefixed and suffixed model identifiers without arbitrary text or paths.
pub fn model_name(text: &str) -> Option<String> {
    (!text.is_empty()
        && text.len() <= 160
        && !text.contains("..")
        && text.split('/').count() <= 2
        && text
            .split('/')
            .all(|part| part.starts_with(|c: char| c.is_ascii_alphanumeric()))
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/[]".contains(&b)))
    .then(|| text.into())
}

/// Accept only bounded identifiers and scalar counters at the remote inventory boundary.
pub fn project(value: &serde_json::Value) -> Option<Session> {
    sanitize(Session::deserialize(value).ok()?)
}

/// Normalize a summary produced by the local reader or decoded from a remote reply.
pub fn sanitize(mut row: Session) -> Option<Session> {
    let digest = |text: &str| text.len() == 16 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !digest(&row.id) {
        return None;
    }
    let identifier = |text: &str, extra: &[u8]| {
        !text.is_empty()
            && text.len() <= 160
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
    };
    row.repository = row.repository.filter(|tag| digest(tag));
    row.started = row.started.filter(|at| *at >= 0);
    row.last = row.last.filter(|at| *at >= row.started.unwrap_or_default());
    row.ended = row
        .ended
        .filter(|at| row.last.is_some_and(|last| (0..=last).contains(at)));
    row.model = row.model.as_deref().and_then(model_name);
    row.branch = row.branch.filter(|text| {
        text.strip_prefix("codex/batch-")
            .is_some_and(|name| identifier(name, b"._-/"))
    });
    row.item = row
        .item
        .filter(|text| crate::run::record::valid_item_key(text));
    row.role = row.role.filter(|role| {
        matches!(
            role.as_str(),
            "implement"
                | "fix"
                | "writer"
                | "review"
                | "coordinator"
                | "orchestrate"
                | "research"
                | "plan"
                | "judge"
                | "routing"
                | "plan-order"
                | "unknown"
        )
    });
    row.role_at = row.role_at.filter(|at| *at >= 0 && row.role.is_some());
    row.writer_seen &= row.role_at.is_some();
    Some(row)
}

#[cfg(test)]
#[path = "harness_tests.rs"]
mod tests;
