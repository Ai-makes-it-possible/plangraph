//! Join a reproducible spec inventory to a complete Keeper export without writing.

use super::{
    prerequisite_git::{link_mismatch, Inventory},
    prerequisites::Prerequisites,
};
use pg_worker_core::run::record::valid_item_key as valid_key;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

const EXPORT_ROUTE: &str = "/v1/snapshot?fmt=json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    route: String,
    record_count: usize,
    snapshot: Snapshot,
}

#[derive(Deserialize)]
struct Snapshot {
    head_seq: u64,
    items: Vec<Item>,
    aliases: BTreeMap<String, String>,
    #[serde(default, rename = "filter", deserialize_with = "has_filter")]
    filtered: bool,
}

/// Preserve the presence of Keeper's filter marker, including a null value.
fn has_filter<'de, D: serde::Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(input).map(|_| true)
}

#[derive(Deserialize)]
struct Item {
    key: String,
    kind: String,
    state: String,
    depends_on: Vec<String>,
    design_ref: Option<String>,
}

/// List packet and edge discrepancies in a stable order with export coverage.
pub(super) fn report(repo: &Path, rev: &str, file: &Path) -> Result<Value, String> {
    let file = std::fs::File::open(file).map_err(|_| "cannot open Keeper snapshot export")?;
    let export: Export = serde_json::from_reader(file)
        .map_err(|err| format!("invalid Keeper snapshot export: {err}"))?;
    if export.route != EXPORT_ROUTE
        || export.snapshot.filtered
        || export.record_count != export.snapshot.items.len()
    {
        return Err("Keeper export lacks unfiltered snapshot coverage".into());
    }
    let snapshot = export.snapshot;
    let mut items = BTreeMap::new();
    let mut findings = Vec::new();
    for (row, item) in snapshot.items.iter().enumerate() {
        let known_state = matches!(
            item.state.as_str(),
            "open" | "claimed" | "in_review" | "done" | "cancelled"
        );
        let bad_dependency = item.depends_on.iter().any(|dep| !valid_key(dep));
        if !valid_key(&item.key) || !known_state || bad_dependency {
            // A masked or malformed row is a finding of its own; the rest is still reported.
            // A key that failed validation may be masked or arbitrary text: name only the row.
            findings.push(if valid_key(&item.key) {
                json!({"key": item.key, "reason": "invalid_keeper_row"})
            } else {
                json!({"row": row + 1, "reason": "invalid_keeper_row"})
            });
            if !valid_key(&item.key) || !known_state {
                continue;
            }
        }
        if items.insert(item.key.as_str(), item).is_some() {
            return Err("duplicate Keeper snapshot row".into());
        }
    }
    for (old, new) in &snapshot.aliases {
        if !valid_key(old)
            || !valid_key(new)
            || !items.contains_key(resolve(old, &snapshot.aliases)?)
        {
            return Err("invalid Keeper snapshot alias".into());
        }
    }
    let inventory = Inventory::read(repo, rev, Instant::now() + Duration::from_secs(60))?;
    let mut matched = BTreeSet::new();
    let mut legacy = 0;
    let mut active_legacy = 0;
    for stem in inventory.stems() {
        let path = format!("docs/specs/{stem}.md");
        let (key, requirements) = match inventory.packet(stem, None) {
            Ok(packet) => packet,
            Err(reason) => {
                findings.push(json!({"path": path, "reason": reason}));
                match inventory.card_owner(stem) {
                    Some((key, true)) => (key, None),
                    Some((key, false)) => {
                        matched.insert(key);
                        continue;
                    }
                    None => {
                        matched.extend(
                            items
                                .values()
                                .filter(|item| item.design_ref.as_deref() == Some(path.as_str()))
                                .map(|item| item.key.clone()),
                        );
                        continue;
                    }
                }
            }
        };
        matched.insert(key.clone());
        let item = items.get(key.as_str()).filter(|item| item.kind == "lane");
        if item.is_none() {
            findings.push(json!({"key": key, "path": path, "reason": "orphan_packet"}));
        }
        if requirements.is_some()
            && item.is_some_and(|item| link_mismatch(&key, item.design_ref.as_deref()))
        {
            findings.push(json!({"key": key, "path": path, "reason": "unverified_packet"}));
        }
        match requirements {
            Some(req) => findings.extend(requirements_report(
                &key,
                &req,
                item,
                &items,
                &snapshot.aliases,
            )?),
            None => {
                legacy += 1;
                if item.is_some_and(|item| {
                    matches!(item.state.as_str(), "open" | "claimed" | "in_review")
                }) {
                    active_legacy += 1;
                }
                findings.push(
                    json!({"key": key, "path": path, "reason": "legacy_classification_needed"}),
                );
                findings.push(json!({"key": key, "path": path, "reason": "ambiguous_requirements",
                    "detail": "Review legacy dispatch prose and confirm unresolved predecessor or approval requirements."}));
            }
        }
    }
    for item in items.values() {
        if item.kind == "lane" && !matched.contains(&item.key) {
            findings.push(
                json!({"key": item.key, "state": item.state, "reason": "lane_without_packet"}),
            );
        }
    }
    Ok(json!({
        "revision": rev,
        "head_seq": snapshot.head_seq,
        "record_count": export.record_count,
        "legacy_review_required": legacy,
        "active_legacy_lanes": active_legacy,
        "findings": findings,
    }))
}

/// Emit each independent drift reason, even when an ordinary edge blocks the lane.
fn requirements_report(
    key: &str,
    req: &Prerequisites,
    item: Option<&&Item>,
    items: &BTreeMap<&str, &Item>,
    aliases: &BTreeMap<String, String>,
) -> Result<Vec<Value>, String> {
    let mut findings = Vec::new();
    if let Some(item) = item {
        let stored = canonical_keys(item.depends_on.iter(), aliases)?;
        for needed in canonical_keys(req.items.iter(), aliases)? {
            let state = items
                .get(needed)
                .map_or("unknown", |row| row.state.as_str());
            if !stored.contains(needed) {
                findings.push(json!({"key": key, "prerequisite": needed, "state": state, "reason": "missing_edge"}));
            }
            if needed == key || matches!(state, "cancelled" | "unknown") {
                findings.push(json!({"key": key, "prerequisite": needed, "state": state, "reason": "invalid_prerequisite"}));
            } else if state != "done" {
                findings.push(json!({"key": key, "prerequisite": needed, "state": state, "reason": "unmet_prerequisite"}));
            }
        }
    }
    for id in &req.questions {
        findings.push(json!({"key": key, "id": id, "reason": "open_question"}));
    }
    if req.held {
        findings.push(json!({"key": key, "reason": "held_at_dispatch"}));
    }
    Ok(findings)
}

/// Resolve aliases before comparing dependency identities.
fn canonical_keys<'a>(
    keys: impl Iterator<Item = &'a String>,
    aliases: &'a BTreeMap<String, String>,
) -> Result<BTreeSet<&'a str>, String> {
    keys.map(|key| resolve(key, aliases)).collect()
}

/// Follow the same bounded Keeper alias chain and reject a cyclic or incomplete export.
fn resolve<'a>(mut key: &'a str, aliases: &'a BTreeMap<String, String>) -> Result<&'a str, String> {
    for _ in 0..=16 {
        match aliases.get(key) {
            Some(next) => key = next,
            None => return Ok(key),
        }
    }
    Err("Keeper snapshot alias chain exceeds the resolution limit".into())
}
