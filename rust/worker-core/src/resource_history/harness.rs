//! The allowlisted session summary carried by the fleet inventory.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Token counters retain the categories reported by each harness.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub struct Tokens {
    pub input: u64,
    pub cached_input: u64,
    pub cache_creation: u64,
    pub output: u64,
    pub reasoning: u64,
    pub total: u64,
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
    pub tokens: Option<Tokens>,
}

pub const MAX_RECORDS: usize = 256;
pub const INVENTORY: &str = ".local/state/plangraph/agents-view.json";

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

/// Accept only bounded identifiers and scalar counters at the remote inventory boundary.
pub fn project(value: &serde_json::Value) -> Option<Session> {
    let mut row: Session = serde_json::from_value(value.clone()).ok()?;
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
    row.model = row.model.filter(|text| identifier(text, b"._-"));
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
                | "unknown"
        )
    });
    Some(row)
}
