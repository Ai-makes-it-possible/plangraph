//! Decode the canonical Keeper task, including scope stored in older notes.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Task {
    pub key: String,
    #[serde(default, deserialize_with = "null_default")]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub done_criteria: Value,
    #[serde(default, deserialize_with = "null_default")]
    pub files: Vec<String>,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(flatten)]
    pub fields: BTreeMap<String, Value>,
}

/// Treat a null Keeper metadata field like an omitted field.
pub fn null_default<'de, D, T>(de: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(de)?.unwrap_or_default())
}

/// Current keeper folds unknown create fields into `note` as `name: JSON/value`.
/// Decode only explicit metadata labels; never infer scope or PRs from prose.
pub fn decode_task(v: &Value) -> Result<Task, String> {
    let mut v = v.clone();
    if !v.is_object() {
        return Err("invalid keeper item".into());
    }
    if v.get("note")
        .is_some_and(|n| !n.is_null() && !n.is_string())
    {
        return Err("invalid keeper note".into());
    }
    if v.get("context")
        .is_some_and(|c| !c.is_null() && !c.is_object())
    {
        return Err("invalid keeper context".into());
    }
    let explicit: BTreeSet<String> = v
        .as_object()
        .expect("checked object")
        .iter()
        .filter(|(_, v)| !v.is_null())
        .map(|(k, _)| k.clone())
        .collect();
    let note = v["note"].as_str().unwrap_or("").to_string();
    for line in note.lines() {
        let Some((name, value)) = line.split_once(": ") else {
            continue;
        };
        if !matches!(
            name,
            "files"
                | "pr_state"
                | "pr"
                | "pr_url"
                | "pr_number"
                | "pull_request"
                | "open_pr"
                | "ci_fix"
                | "in_merge_batch"
                | "merge_batch"
                | "category"
        ) {
            continue;
        }
        if explicit.contains(name) {
            continue;
        }
        v[name] = serde_json::from_str(value).unwrap_or_else(|_| json!(value));
    }
    if let Some(path) = v["files"].as_str() {
        v["files"] = if path.is_empty() {
            json!([])
        } else {
            json!([path])
        };
    }
    let task: Task = serde_json::from_value(v).map_err(|_| "invalid keeper item metadata")?;
    if task.key.is_empty() || !task.key.contains(':') {
        return Err("invalid keeper item key".into());
    }
    Ok(task)
}
