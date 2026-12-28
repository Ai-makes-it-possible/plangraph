//! Read the same specification write set for proposals and overlapping claims.
use crate::run::record::{normalize_item_key, valid_item_key};
use crate::test_postgres::parse_card;
use std::path::Path;

/// Use the normalized bare item ID as a file stem only after validating the qualified key.
pub fn spec_stem(key: &str) -> Option<String> {
    if !valid_item_key(key) {
        return None;
    }
    normalize_item_key(key)
        .split_once(':')
        .map(|(_, bare)| bare.to_owned())
}

/// Read the write set of the YAML spec card for this qualified key.
pub fn write_set(repo: &Path, key: &str) -> Result<Option<Vec<String>>, String> {
    let bare = spec_stem(key).ok_or("no_spec: item key cannot name a spec card")?;
    let path = repo.join("docs/specs").join(format!("{bare}.card.yaml"));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("no_spec: spec card unreadable: {e}")),
    };
    let card = parse_card(&text).map_err(|reason| format!("no_spec: {reason}"))?;
    let entry = card_entry(&card, &bare).ok_or("no_spec: spec card names no write_set")?;
    card_write_set(entry).map(Some)
}

/// Select the card for the requested item.
pub fn card_entry<'a, 'text>(
    card: &'a saphyr::Yaml<'text>,
    bare: &str,
) -> Option<&'a saphyr::Yaml<'text>> {
    card.as_mapping_get("cards")?.as_mapping_get(bare)
}

/// Normalize every entry in the requested item's write set.
pub fn card_write_set(entry: &saphyr::Yaml<'_>) -> Result<Vec<String>, String> {
    let entries = entry
        .as_mapping_get("write_set")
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
        .collect()
}

/// Find an outside claimed item whose reported scope or spec write set overlaps this start.
pub fn rival(
    repo: &Path,
    snapshot: &serde_json::Value,
    key: &str,
    files: &[String],
    batch: &[String],
) -> Result<Option<String>, String> {
    let now = chrono::Utc::now();
    let others = snapshot["items"]
        .as_array()
        .ok_or("snapshot missing items")?;
    for other in others {
        let Some(name) = other["key"].as_str() else {
            continue;
        };
        let lapsed = other["lease_until"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .is_some_and(|at| at < now);
        let project = |k: &str| k.split_once(':').map(|(p, _)| p.to_owned());
        if project(name) != project(key)
            || name == key
            || batch.iter().any(|k| k == name)
            || other["state"] != "claimed"
            || lapsed
        {
            continue;
        }
        // A claim whose scope cannot be read is a rival: unknown files may overlap.
        let overlap = |paths: &[String]| {
            paths
                .iter()
                .any(|a| files.iter().any(|b| super::scope::overlaps(a, b)))
        };
        let note_conflict =
            super::task::decode_task(other).map_or(true, |task| overlap(&task.files));
        // A writer launched from a spec holds its entire write set, even if the keeper note predates it.
        let spec_conflict = match write_set(repo, name) {
            Ok(Some(paths)) => overlap(&paths),
            Ok(None) => false,
            Err(_) => true,
        };
        if note_conflict || spec_conflict {
            return Ok(Some(name.to_owned()));
        }
    }
    Ok(None)
}
