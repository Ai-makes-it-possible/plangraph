//! Spec admission: a feeder writer gets the write set of the item's spec card as its files.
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

/// A packet from before the card still reaches the spec gate, which can rebuild the card from
/// these tree rows.
fn legacy_write_set(specs: &Path, bare: &str) -> Result<Option<Vec<String>>, String> {
    let read = |name: String| std::fs::read_to_string(specs.join(name));
    let (Ok(_), Ok(tree)) = (read(format!("{bare}.md")), read(format!("{bare}.tree.tsv"))) else {
        return Ok(None);
    };
    let files: Vec<String> = tree
        .lines()
        .skip(1)
        .filter_map(|row| {
            let mut columns = row.split('\t');
            let path = columns.next()?;
            (columns.next() == Some("write"))
                .then(|| super::scope::normalized(path))?
                .map(std::borrow::Cow::into_owned)
        })
        .collect();
    Ok((!files.is_empty()).then_some(files))
}

/// The write set of the spec card of `key` (`project:KEY`); the card file is JSON, which YAML reads too.
pub(super) fn write_set(repo: &Path, key: &str) -> Result<Option<Vec<String>>, String> {
    let bare = key.rsplit(':').next().unwrap_or_default();
    let safe = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if bare.is_empty() || !bare.bytes().all(safe) {
        return Err("no_spec: item key cannot name a spec card".into());
    }
    let specs = repo.join("docs/specs");
    let text = match std::fs::read_to_string(specs.join(format!("{bare}.card.yaml"))) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return legacy_write_set(&specs, bare)
        }
        Err(e) => return Err(format!("no_spec: spec card unreadable: {e}")),
    };
    let card: Value =
        serde_json::from_str(&text).map_err(|e| format!("no_spec: spec card is not JSON: {e}"))?;
    let entries = card["cards"][bare]["write_set"]
        .as_array()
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
