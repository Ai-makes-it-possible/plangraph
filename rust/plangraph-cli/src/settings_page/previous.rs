//! Keep the last time a service answered even when it is silent now.
use super::{hide, list::Source, Row};
use pg_worker_core::{
    fleet_series::valid_host,
    hosts::HostRegistry,
    private_words::{PrivateWords, MASK},
    settings_receipt::{registry_host, REGISTRY},
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The rows of the document published before.
pub(super) fn previous_rows(previous: Option<&[u8]>) -> Vec<Value> {
    previous
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        .and_then(|mut document| match document["settings"].take() {
            Value::Array(rows) => Some(rows),
            _ => None,
        })
        .unwrap_or_default()
}

/// Split a registry setting id at the known limit path, allowing dots in computer names.
fn registry_key(id: &str) -> Option<Vec<String>> {
    let (_, path) = id.split_once('#').filter(|(file, _)| *file == REGISTRY)?;
    let rest = path.strip_prefix("hosts.")?;
    let parts: Vec<_> = rest.split('.').collect();
    (1..parts.len()).rev().find_map(|end| {
        let mut key = vec!["hosts".into(), parts[..end].join(".")];
        key.extend(parts[end..].iter().map(|part| (*part).to_owned()));
        registry_host(REGISTRY, &key).is_some().then_some(key)
    })
}

/// An unambiguous registry row after resolving the host's former name.
pub(super) struct PriorLimit<'a> {
    pub(super) key: Vec<String>,
    answered_at: Option<&'a str>,
}

/// Recover prior rows and times under the computer's current name when it can be resolved.
pub(super) fn registry_rows<'a>(
    previous: &'a [Value],
    registry: Option<&HostRegistry>,
) -> BTreeMap<String, PriorLimit<'a>> {
    let mut resolved = BTreeMap::<String, PriorLimit<'a>>::new();
    for (id, row) in unique_registry_rows(previous) {
        let Some(mut key) = registry_key(id) else {
            continue;
        };
        if !valid_host(&key[1]) || key[1] == hide::HIDDEN {
            continue;
        }
        if let Some(registry) = registry {
            let Some(host) = registry.resolve(&key[1]) else {
                continue;
            };
            key[1].clone_from(&host.id);
        }
        let id = format!("{REGISTRY}#{}", key.join("."));
        let found = resolved.entry(id).or_insert_with(|| PriorLimit {
            key,
            answered_at: None,
        });
        found.answered_at = found.answered_at.max(registry_answer_time(row));
    }
    resolved
}

fn registry_answer_time(row: &Value) -> Option<&str> {
    (row["registry_answer"] == true).then(|| row["answered_at"].as_str())?
}

/// Numbered copies identify collisions whose ordering cannot identify a computer.
fn unique_registry_rows(previous: &[Value]) -> BTreeMap<&str, &Value> {
    let mut rows = BTreeMap::new();
    let mut repeated = BTreeSet::new();
    for (id, row) in previous
        .iter()
        .filter(|row| row["registry"] == true)
        .filter_map(|row| Some((row["id"].as_str()?, row)))
    {
        if let Some((base, _)) = id.rsplit_once(" (") {
            repeated.insert(base);
        } else if rows.insert(id, row).is_some() {
            repeated.insert(id);
        }
    }
    rows.retain(|id, _| !repeated.contains(id));
    rows
}

/// A silent source keeps earlier rows as unknown and omits keys the catalogue now excludes.
pub(super) fn lost(
    previous: &[Value],
    source: &Source,
    reason: &str,
    words: &PrivateWords,
    rows: &mut Vec<Row>,
) {
    let own = format!("{}#", source.file);
    let mut replacements = BTreeMap::<String, usize>::new();
    for row in rows
        .iter()
        .filter(|row| row.registry && row.id.starts_with(&own))
    {
        *replacements.entry(row.id.clone()).or_default() += 1;
    }
    let kept = previous.iter().filter_map(|row| {
        let text = |name: &str| row[name].as_str().map(str::to_owned);
        let id = text("id")?;
        let base = id.split(" (").next()?;
        let key: Vec<_> = base
            .strip_prefix(&own)?
            .split('.')
            .map(str::to_owned)
            .collect();
        let limit_key = registry_key(base);
        let key = limit_key.as_ref().unwrap_or(&key);
        let entry = source.entry(key);
        if entry.is_some_and(|entry| entry.not_a_setting.is_some()) {
            return None;
        }
        let mut anonymous_at = None;
        let registry = if let Some(key) = limit_key
            .filter(|key| entry.is_none_or(|entry| entry.uses_registry_receipt(&source.file, key)))
        {
            // Report-only rows handle named limits. A masked row can only be kept anonymously.
            let host = &key[1];
            if entry.is_none() || (valid_host(host) && host != hide::HIDDEN) {
                return None;
            }
            if let Some(count) = replacements.get_mut(base) {
                if *count > 0 {
                    *count -= 1;
                    return None;
                }
                // A replacement might be any of the former masked rows.
            } else if row["registry"] == true {
                anonymous_at = registry_answer_time(row).map(str::to_owned);
            }
            true
        } else {
            false
        };
        Some(Row {
            id,
            subject: text("subject")?,
            name: text("name")?,
            value: None,
            default: None,
            hidden: row["hidden"] == true,
            file: source.shown().to_owned(),
            line: None,
            hosts: text("hosts")?,
            projects: text("projects")?,
            in_force: "unknown",
            running: None,
            reason: Some(reason.into()),
            registry_answer: anonymous_at.is_some(),
            answered_at: anonymous_at,
            seen_on: None,
            registry,
        })
    });
    rows.extend(kept.map(|mut row| {
        mask_names(&mut row, &own, words);
        row
    }));
}

/// A kept row was labelled under the words of its day: a name they mask now is taken out of
/// every text that was made from it.
fn mask_names(row: &mut Row, own: &str, words: &PrivateWords) {
    let key = row.id.strip_prefix(own).unwrap_or_default().split('.');
    let names: Vec<String> = key
        .map(|part| part.split(" (").next().unwrap_or(part))
        .chain([row.hosts.as_str(), row.projects.as_str()])
        .filter(|name| !name.is_empty() && words.mask(name) != *name)
        .map(str::to_owned)
        .collect();
    for name in &names {
        let texts = [
            &mut row.id,
            &mut row.name,
            &mut row.file,
            &mut row.hosts,
            &mut row.projects,
        ];
        for text in texts {
            *text = text.replace(name.as_str(), MASK);
        }
    }
}

/// A silent reader keeps the time of its own last answer for the same setting.
pub(super) fn remember(
    rows: &mut [Row],
    previous: &[Value],
    prior_limits: &BTreeMap<String, PriorLimit<'_>>,
) {
    let answered: BTreeMap<&str, &str> = previous
        .iter()
        .filter(|row| row["registry"] != true)
        .filter_map(|row| Some((row["id"].as_str()?, row["answered_at"].as_str()?)))
        .collect();
    let previous_registry = unique_registry_rows(previous);
    let repeated: BTreeSet<String> = rows
        .iter()
        .filter(|row| row.registry)
        .filter_map(|row| row.id.rsplit_once(" (").map(|(base, _)| base.to_owned()))
        .collect();
    for row in rows.iter_mut().filter(|row| row.answered_at.is_none()) {
        let at = if row.registry {
            prior_limits
                .get(&row.id)
                .and_then(|limit| limit.answered_at)
                .or_else(|| {
                    if repeated.contains(row.id.as_str()) {
                        return None;
                    }
                    let key = registry_key(&row.id)?;
                    let host = &key[1];
                    if valid_host(host) && host != hide::HIDDEN {
                        return None;
                    }
                    registry_answer_time(previous_registry.get(row.id.as_str())?)
                })
        } else {
            answered.get(row.id.as_str()).copied()
        };
        row.answered_at = at.map(str::to_owned);
        row.registry_answer = row.registry && row.answered_at.is_some();
    }
}
