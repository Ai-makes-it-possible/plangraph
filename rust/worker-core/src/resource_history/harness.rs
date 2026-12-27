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

/// Only a known writing role counts toward writer telemetry.
pub fn writer_role(role: &str) -> bool {
    matches!(role, "implement" | "fix")
}

/// Accept only bounded identifiers and scalar counters at the remote inventory boundary.
pub fn project(value: &serde_json::Value) -> Option<Session> {
    let mut row: Session = serde_json::from_value(value.clone()).ok()?;
    if row.id.len() != 16 || !row.id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let identifier = |text: &str, extra: &[u8]| {
        !text.is_empty()
            && text.len() <= 160
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
    };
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
