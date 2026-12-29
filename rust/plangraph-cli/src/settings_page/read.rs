//! A settings file as a flat list of keys, each with its value and line.
use super::list::{Format, Source};
use serde_json::value::RawValue;
use std::collections::HashMap;
use toml_edit::{Item, TableLike, Value};

/// One key with its value as text; a list of plain values is one value.
#[derive(Debug, PartialEq)]
pub struct Leaf {
    pub key: Vec<String>,
    pub value: String,
    pub line: Option<usize>,
    pub unsigned: Option<u64>,
}

/// Every key of `text`, or `None` where it cannot be parsed. With `commented`, an env example
/// also gives the keys it has commented out.
pub fn leaves(source: &Source, text: &str, commented: bool) -> Option<Vec<Leaf>> {
    match source.format {
        Format::Toml => toml_leaves(text),
        Format::Json => json_leaves(source, text),
        Format::Env => Some(env_leaves(text, commented)),
        Format::Unit => Some(unit_leaves(text)),
        Format::Agents => None,
    }
}

/// The line, from 1, of a byte position.
fn line_at(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

/// The keys of a TOML file.
fn toml_leaves(text: &str) -> Option<Vec<Leaf>> {
    let document = toml_edit::ImDocument::parse(text).ok()?;
    let mut found = Vec::new();
    table(document.as_table(), &mut Vec::new(), text, &mut found);
    Some(found)
}

/// The keys below one table.
fn table(entries: &dyn TableLike, path: &mut Vec<String>, text: &str, found: &mut Vec<Leaf>) {
    for (name, item) in entries.iter() {
        path.push(name.to_owned());
        match item {
            Item::Table(inner) => table(inner, path, text, found),
            Item::ArrayOfTables(rows) => {
                for (index, row) in rows.iter().enumerate() {
                    path.push(label(row, index));
                    table(row, path, text, found);
                    path.pop();
                }
            }
            Item::Value(value) => one(value, path, text, found),
            Item::None => {}
        }
        path.pop();
    }
}

/// The key or keys of one value.
fn one(value: &Value, path: &mut Vec<String>, text: &str, found: &mut Vec<Leaf>) {
    let line = value.span().map(|span| line_at(text, span.start));
    let shown = match value {
        Value::InlineTable(inner) => return table(inner, path, text, found),
        Value::Array(rows) if rows.iter().any(Value::is_inline_table) => {
            for (index, row) in rows.iter().enumerate() {
                if let Some(row) = row.as_inline_table() {
                    path.push(label(row, index));
                    table(row, path, text, found);
                    path.pop();
                }
            }
            return;
        }
        Value::Array(rows) => rows.iter().map(plain).collect::<Vec<_>>().join(", "),
        value => plain(value),
    };
    found.push(Leaf {
        key: path.clone(),
        value: shown,
        line,
        unsigned: None,
    });
}

/// A row of a list is named by its `id` or `host`, else by its place.
fn label(row: &dyn TableLike, index: usize) -> String {
    ["id", "host"]
        .iter()
        .find_map(|key| row.get(key)?.as_str())
        .map_or_else(|| index.to_string(), str::to_owned)
}

/// A plain value without its quotes.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.value().clone(),
        Value::Integer(number) => number.value().to_string(),
        Value::Float(number) => number.value().to_string(),
        Value::Boolean(flag) => flag.value().to_string(),
        other => other.to_string().trim().to_owned(),
    }
}

/// The keys of a JSON file.
fn json_leaves(source: &Source, text: &str) -> Option<Vec<Leaf>> {
    let document: serde_json::Value = serde_json::from_str(text).ok()?;
    if source.file == pg_worker_core::settings_receipt::REGISTRY && !document["hosts"].is_array() {
        return None;
    }
    let raw: &RawValue = serde_json::from_str(text).ok()?;
    let mut found = Vec::new();
    json(&document, raw, &mut Vec::new(), text, &mut found);
    Some(found)
}

/// The members of an object as they stand in the text.
fn members(raw: &RawValue) -> HashMap<String, &RawValue> {
    serde_json::from_str(raw.get()).unwrap_or_default()
}

/// The keys below one JSON value; `raw` is the part of `text` that writes it.
fn json(
    value: &serde_json::Value,
    raw: &RawValue,
    path: &mut Vec<String>,
    text: &str,
    found: &mut Vec<Leaf>,
) {
    use serde_json::Value as Json;
    let plain = |value: &Json| match value {
        Json::String(text) => text.clone(),
        other => other.to_string(),
    };
    let shown = match value {
        Json::Object(entries) => {
            let parts = members(raw);
            for (name, inner) in entries {
                if let Some(part) = parts.get(name) {
                    path.push(name.clone());
                    json(inner, part, path, text, found);
                    path.pop();
                }
            }
            return;
        }
        Json::Array(rows) if rows.iter().any(Json::is_object) => {
            let parts: Vec<&RawValue> = serde_json::from_str(raw.get()).unwrap_or_default();
            for (index, (row, part)) in rows.iter().zip(parts).enumerate() {
                let label = ["id", "host", "target"]
                    .iter()
                    .find_map(|key| row[*key].as_str());
                path.push(label.map_or_else(|| index.to_string(), str::to_owned));
                json(row, part, path, text, found);
                path.pop();
            }
            return;
        }
        Json::Array(rows) => rows.iter().map(plain).collect::<Vec<_>>().join(", "),
        value => plain(value),
    };
    // A part of the text is a slice of it, so its place is the distance between the two.
    let at = raw.get().as_ptr() as usize - text.as_ptr() as usize;
    found.push(Leaf {
        key: path.clone(),
        value: shown,
        line: Some(line_at(text, at)),
        unsigned: value.as_u64(),
    });
}

/// The `NAME=value` lines of an environment file.
fn env_leaves(text: &str, commented: bool) -> Vec<Leaf> {
    let mut found = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let mut line = line.trim();
        if let Some(rest) = line.strip_prefix('#') {
            if !commented {
                continue;
            }
            line = rest.trim_start();
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let variable = key.len() > 1
            && key
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
        if variable {
            found.push(Leaf {
                key: vec![key.into()],
                value: value.trim().trim_matches(['"', '\'']).into(),
                line: Some(index + 1),
                unsigned: None,
            });
        }
    }
    found
}

/// `Key=value` lines of a systemd unit under their section; a repeated key is one list.
fn unit_leaves(text: &str) -> Vec<Leaf> {
    let mut found: Vec<Leaf> = Vec::new();
    let mut section = String::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.into();
        } else if let Some((key, value)) = line.split_once('=') {
            if line.starts_with(['#', ';']) {
                continue;
            }
            let key = vec![section.clone(), key.trim().into()];
            match found.iter_mut().find(|leaf| leaf.key == key) {
                Some(leaf) => leaf.value = format!("{}, {}", leaf.value, value.trim()),
                None => found.push(Leaf {
                    key,
                    value: value.trim().into(),
                    line: Some(index + 1),
                    unsigned: None,
                }),
            }
        }
    }
    found
}
