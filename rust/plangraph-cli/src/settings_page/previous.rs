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
    let mut keys = BTreeMap::new();
    let mut repeated = BTreeSet::new();
    for (id, row) in previous
        .iter()
        .filter_map(|row| Some((row["id"].as_str()?, row)))
    {
        if let Some((base, _)) = id.rsplit_once(" (") {
            repeated.insert(base);
        } else if let Some(key) = registry_key(id) {
            let host = &key[1];
            if valid_host(host)
                && host != hide::HIDDEN
                && keys
                    .insert(
                        id,
                        PriorLimit {
                            key,
                            answered_at: row["answered_at"].as_str(),
                        },
                    )
                    .is_some()
            {
                repeated.insert(id);
            }
        }
    }
    let mut resolved = BTreeMap::<String, PriorLimit<'a>>::new();
    for (id, mut row) in keys {
        if repeated.contains(id) {
            continue;
        }
        if let Some(host) = registry.and_then(|registry| registry.resolve(&row.key[1])) {
            row.key[1].clone_from(&host.id);
        }
        let id = format!("{REGISTRY}#{}", row.key.join("."));
        let found = resolved.entry(id).or_insert_with(|| PriorLimit {
            key: row.key,
            answered_at: None,
        });
        found.answered_at = found.answered_at.max(row.answered_at);
    }
    resolved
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
    let kept = previous.iter().filter_map(|row| {
        let text = |name: &str| row[name].as_str().map(str::to_owned);
        let id = text("id")?;
        let key: Vec<_> = id
            .strip_prefix(&own)?
            .split('.')
            .map(str::to_owned)
            .collect();
        if registry_key(id.split(" (").next()?).is_some() {
            return None;
        }
        if source
            .entry(&key)
            .is_some_and(|entry| entry.not_a_setting.is_some())
        {
            return None;
        }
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
            answered_at: None,
            seen_on: None,
            registry: false,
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

/// A service that is silent now keeps the time of its last answer.
pub(super) fn remember(
    rows: &mut [Row],
    previous: &[Value],
    prior_limits: &BTreeMap<String, PriorLimit<'_>>,
) {
    let answered: BTreeMap<&str, &str> = previous
        .iter()
        .filter_map(|row| Some((row["id"].as_str()?, row["answered_at"].as_str()?)))
        .collect();
    for row in rows.iter_mut().filter(|row| row.answered_at.is_none()) {
        let at = if row.registry {
            prior_limits
                .get(&row.id)
                .and_then(|limit| limit.answered_at)
        } else {
            answered.get(row.id.as_str()).copied()
        };
        row.answered_at = at.map(str::to_owned);
    }
}
