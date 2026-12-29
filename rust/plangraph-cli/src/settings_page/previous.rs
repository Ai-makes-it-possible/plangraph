//! Keep the last time a service answered even when it is silent now.
use super::{list::Source, Row};
use pg_worker_core::{
    private_words::{PrivateWords, MASK},
    settings_receipt::registry_host,
};
use serde_json::Value;
use std::collections::BTreeMap;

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
        let unsuffixed: Vec<_> = key
            .iter()
            .map(|part| part.split(" (").next().unwrap_or(part).to_owned())
            .collect();
        if registry_host(&source.file, &unsuffixed).is_some() {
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
pub(super) fn remember(rows: &mut [Row], previous: &[Value]) {
    let answered: BTreeMap<&str, &str> = previous
        .iter()
        .filter_map(|row| Some((row["id"].as_str()?, row["answered_at"].as_str()?)))
        .collect();
    for row in rows
        .iter_mut()
        .filter(|row| row.answered_at.is_none() && !row.registry)
    {
        row.answered_at = answered.get(row.id.as_str()).map(|&at| at.to_owned());
    }
}
