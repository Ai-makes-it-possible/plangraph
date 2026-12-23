//! Spec admission: a feeder writer gets the write set of the item's spec card as its files.
use pg_worker_core::run::record::{normalize_item_key, valid_item_key};
use serde_json::{json, Value};
use std::path::Path;

/// The ready list with only the items whose spec card (`docs/specs/<KEY>.card.yaml` in `repo`)
/// names a write set, each with `files` set to that write set, and a `no_spec` skip row for every
/// other item, so no writer is ever started without an editable file list.
pub fn with_spec_write_sets(ready: &Value, repo: &Path) -> (Value, Vec<Value>) {
    let mut admitted = ready.clone();
    let mut skipped = Vec::new();
    if let Some(items) = admitted["items"].as_array_mut() {
        items.retain_mut(
            |item| match write_set(repo, item["key"].as_str().unwrap_or("")) {
                Ok(Some(files)) => {
                    item["files"] = json!(files);
                    true
                }
                Ok(None) => {
                    skipped.push(json!({"item_key":item["key"],"reason":"no_spec"}));
                    false
                }
                Err(reason) => {
                    skipped.push(json!({"item_key":item["key"],"reason":reason}));
                    false
                }
            },
        );
    }
    (admitted, skipped)
}

/// Read the write set of the YAML spec card for this qualified key.
pub(super) fn write_set(repo: &Path, key: &str) -> Result<Option<Vec<String>>, String> {
    if !valid_item_key(key) {
        return Err("no_spec: item key cannot name a spec card".into());
    }
    let key = normalize_item_key(key);
    let (_, bare) = key
        .split_once(':')
        .expect("validated key contains a project");
    let path = repo.join("docs/specs").join(format!("{bare}.card.yaml"));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("no_spec: spec card unreadable: {e}")),
    };
    let card = pg_worker_core::test_postgres::parse_card(&text)
        .map_err(|reason| format!("no_spec: {reason}"))?;
    let entries = card
        .as_mapping_get("cards")
        .and_then(|cards| cards.as_mapping_get(bare))
        .and_then(|item| item.as_mapping_get("write_set"))
        .and_then(saphyr::Yaml::as_sequence)
        .filter(|files| !files.is_empty())
        .ok_or("no_spec: spec card names no write_set")?;
    entries
        .iter()
        .map(|file| {
            file.as_str()
                .and_then(super::scope::normalized)
                .map(std::borrow::Cow::into_owned)
                .ok_or_else(|| "no_spec: write_set has an invalid file".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}
