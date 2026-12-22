//! The item keys a writer brief and a launch card name: one reading for the spawner's lane
//! admission and the hand launch in front of it.

use crate::run::record::{normalize_item_key, valid_item_key};
use serde_json::Value;
use std::collections::BTreeSet;

/// The header line of a versioned batch input.
pub const BATCH_PREFIX: &str = "PLANGRAPH-BATCH-INPUT-V1\n";

/// The JSON payload of a versioned batch input, after either line ending of its header.
pub fn batch_payload(text: &str) -> Option<&str> {
    text.strip_prefix(BATCH_PREFIX).or_else(|| {
        text.strip_prefix(BATCH_PREFIX.trim_end_matches('\n'))?
            .strip_prefix("\r\n")
    })
}

/// The plan-item keys a plain writer brief names, one fixed statement form per line: `## key`,
/// `### key`, `Plan item: key`, `Item key: key`, each followed by nothing, a space or a bar.
/// The key is the whole token up to that. Only a `##`/`###` heading with title text after the
/// token (`## key: title`) reads its last colon as the separator of the title; a token before a
/// bar (`### key: | title`) or alone on its line keeps it, as run records store it.
pub fn statement_keys(brief: &str) -> Vec<String> {
    let found: BTreeSet<String> = brief.lines().filter_map(statement_key).collect();
    found.into_iter().collect()
}

fn statement_key(line: &str) -> Option<String> {
    let (heading, rest) = if let Some(rest) = line.strip_prefix("### ").or(line.strip_prefix("## "))
    {
        (true, rest)
    } else {
        (
            false,
            line.strip_prefix("Plan item: ")
                .or(line.strip_prefix("Item key: "))?,
        )
    };
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || "._:-".contains(c)))
        .unwrap_or(rest.len());
    let (token, after) = rest.split_at(end);
    if !(after.is_empty() || after.starts_with([' ', '\t', '|', '\r'])) {
        return None;
    }
    let title = after.trim_start();
    let titled = heading && !title.is_empty() && !title.starts_with('|');
    let key = token.strip_suffix(':').filter(|_| titled).unwrap_or(token);
    valid_item_key(key).then(|| normalize_item_key(key))
}

/// The item keys a launch card names: its singular `item_key` (else `item`, else the key the
/// spawner inherits from `PLANGRAPH_SPAWN_ITEM`, the precedence of the run record) and each
/// member of a batch card, those the record grammar accepts.
pub fn card_keys(card: &Value, inherited: Option<String>) -> Vec<String> {
    let blank = |value: &Value| value.is_null() || value.as_str() == Some("");
    let singular = [&card["item_key"], &card["item"]];
    let mut keys: Vec<String> = if singular.into_iter().all(blank) {
        inherited.into_iter().collect()
    } else {
        singular
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect()
    };
    keys.extend(
        card["item_keys"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str().map(str::to_owned)),
    );
    keys.retain(|key| valid_item_key(key));
    keys
}
