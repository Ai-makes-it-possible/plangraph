//! Shared wire types and key validation for writer launches.
use crate::run::record::valid_item_key;
use serde::Deserialize;
use serde_json::Value;

pub const PREFIX: &str = "PLANGRAPH-BATCH-INPUT-V1\n";

/// Versioned writer request shared by placement and the writer renderer.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchInput {
    pub items: Vec<Item>,
    pub run: RunValues,
    #[serde(default)]
    pub lane_override: Option<String>,
}

/// One explicitly assigned writer item.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub key: String,
    pub title: String,
    pub brief: String,
}

/// Host-supplied run instructions for the writer.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunValues {
    pub name: String,
    pub worktree: String,
    pub base: String,
    pub writer_family: String,
    pub status_file: String,
    /// Older producers still send their own list; the brief names the one stamp command instead.
    #[serde(default)]
    pub fast_checks: Vec<String>,
    /// The writer pushes `lane/<NAME>` with its receipt once per round, on the stamped final
    /// head; a producer whose host pushes the accepted head itself (the feeder) sets this to
    /// `false`.
    #[serde(default = "push_by_default")]
    pub push: bool,
    pub review_cmd: String,
    pub review_wait_seconds: u64,
    pub round_cap: u8,
    pub trailers: Vec<String>,
}

/// Ask the writer to publish its receipt unless the host publishes it.
fn push_by_default() -> bool {
    true
}

/// The parsed versioned batch input of `text`; none for a plain brief.
pub fn decode(text: &str) -> Option<Result<BatchInput, String>> {
    let payload = text.strip_prefix(PREFIX).or_else(|| {
        text.strip_prefix(PREFIX.trim_end_matches('\n'))?
            .strip_prefix("\r\n")
    })?;
    Some(serde_json::from_str(payload).map_err(|err| format!("invalid batch writer input: {err}")))
}

/// Validate explicit card and inherited assignments before computing the launch roster.
pub fn card_keys(card: &Value, inherited: Option<&str>) -> Result<Vec<String>, &'static str> {
    let mut keys = Vec::new();
    for field in ["item_key", "item"] {
        if let Some(value) = card.get(field).filter(|value| !value.is_null()) {
            let key = value.as_str().ok_or("invalid launch card item key")?;
            if !key.is_empty() {
                keys.push(key);
            }
        }
    }
    if keys.is_empty() {
        keys.extend(inherited.filter(|key| !key.is_empty()));
    }
    if let Some(roster) = card.get("item_keys").filter(|value| !value.is_null()) {
        for key in roster.as_array().ok_or("invalid batch member list")? {
            keys.push(key.as_str().ok_or("invalid batch member key")?);
        }
    }
    keys.into_iter()
        .map(|key| {
            valid_item_key(key)
                .then(|| key.to_owned())
                .ok_or("invalid launch card item key")
        })
        .collect()
}

/// Require a member before resolving fixture evidence for a batch.
pub fn require_members(items: &[Item]) -> Result<(), &'static str> {
    if items.is_empty() {
        return Err("batch writer input requires at least one item");
    }
    Ok(())
}

/// Check the member key shared by the renderer and package placement.
pub fn validate_member_key(key: &str) -> Result<(), String> {
    if !valid_item_key(key) {
        return Err(format!(
            "batch writer input item key is not a valid item key: {key:?}"
        ));
    }
    Ok(())
}
