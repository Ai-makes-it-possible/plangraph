//! The allowlisted session summary carried by the fleet inventory.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::OnceLock};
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
    /// The observed turn boundary, independent of session closure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_ended: Option<i64>,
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
    /// Normalize private identifiers before sending or reusing a legacy observation.
    fn normalize_identifiers(&mut self) {
        self.model = self.model.as_deref().and_then(model_name);
        self.branch = self.branch.as_deref().and_then(branch_identity);
        self.item = self
            .item
            .take()
            .filter(|text| crate::run::record::valid_item_key(text));
    }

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

const BRANCH_TAG_PREFIX: &str = "batch-id:";

/// Tag an exact batch ref for comparison with independently verified landing evidence.
pub fn branch_tag(branch: &str) -> Option<String> {
    let name = branch.strip_prefix("codex/batch-")?;
    if !identifier(name, b"._-/") {
        return None;
    }
    let mut digest = Sha256::new();
    digest.update(b"plangraph:harness-branch\0");
    digest.update(branch.as_bytes());
    let digest = format!("{:x}", digest.finalize());
    // Keep each group below the scrubber's long-token thresholds.
    Some(format!(
        "{BRANCH_TAG_PREFIX}{}.{}.{}.{}",
        &digest[..16],
        &digest[16..32],
        &digest[32..48],
        &digest[48..]
    ))
}

/// Accept a canonical tag or convert a legacy clear batch ref at the boundary.
fn branch_identity(value: &str) -> Option<String> {
    if let Some(digest) = value.strip_prefix(BRANCH_TAG_PREFIX) {
        return (digest.len() == 67
            && digest.split('.').all(|group| {
                group.len() == 16
                    && group
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
            }))
        .then(|| value.to_owned());
    }
    branch_tag(value)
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

/// Accept plain model labels and catalogued qualified models with an optional scalar suffix.
pub fn model_name(text: &str) -> Option<String> {
    if text.len() > 160 || text.contains("..") {
        return None;
    }
    let name = if let Some((name, suffix)) = text.split_once('[') {
        let suffix = suffix.strip_suffix(']')?;
        if !model_component(suffix) {
            return None;
        }
        name
    } else {
        text
    };
    let accepted = if name.contains('/') {
        catalogued_models().contains(name)
    } else {
        model_component(name)
    };
    accepted.then(|| text.to_owned())
}

/// Check one path-free model component or suffix.
fn model_component(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphanumeric()) && identifier(text, b"._-")
}

/// Use the shipped model labels for slash-qualified names, which can otherwise be paths.
fn catalogued_models() -> &'static BTreeSet<String> {
    static MODELS: OnceLock<BTreeSet<String>> = OnceLock::new();
    MODELS.get_or_init(|| {
        let catalog: Value =
            serde_json::from_str(include_str!("../../../../catalog/ai-registry.json"))
                .expect("shipped model catalog");
        catalog["models"]
            .as_object()
            .into_iter()
            .flat_map(|models| models.keys().cloned())
            .collect()
    })
}

/// Bound an ASCII telemetry name to the existing identifier size.
fn identifier(text: &str, extra: &[u8]) -> bool {
    !text.is_empty()
        && text.len() <= 160
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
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
    row.repository = row.repository.filter(|tag| digest(tag));
    row.started = row.started.filter(|at| *at >= 0);
    row.last = row.last.filter(|at| *at >= row.started.unwrap_or_default());
    row.ended = row
        .ended
        .filter(|at| row.last.is_some_and(|last| (0..=last).contains(at)));
    row.turn_ended = row.turn_ended.filter(|at| {
        row.last
            .is_some_and(|last| (row.started.unwrap_or_default()..=last).contains(at))
    });
    row.normalize_identifiers();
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
