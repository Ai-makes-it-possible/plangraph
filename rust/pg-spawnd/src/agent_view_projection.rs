//! Public scalar-only projection for the independent agent inventory.
use regex::RegexBuilder;
use serde_json::{json, Value};
use std::path::Path;

// Never expose private patterns or source strings in diagnostics.
pub(super) fn mask_words(data: &mut Value, path: &Path) {
    let patterns = std::fs::read_to_string(path).ok().and_then(|text| {
        text.lines()
            .filter_map(|line| {
                let word = line.trim();
                if word.is_empty() || word.starts_with('#') {
                    return None;
                }
                let (pattern, token) = match word.strip_prefix("re:") {
                    Some(pattern) => (pattern.to_owned(), false),
                    None => (regex::escape(word), true),
                };
                Some(
                    RegexBuilder::new(&pattern)
                        .case_insensitive(true)
                        .build()
                        .map(|regex| (regex, token)),
                )
            })
            .collect::<Result<Vec<_>, _>>()
            .ok()
    });
    let word_spans = |text: &str| {
        let mut spans = Vec::new();
        for (regex, token) in patterns.as_ref().into_iter().flatten() {
            for hit in regex.find_iter(text) {
                if *token
                    && (text[..hit.start()]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric)
                        || text[hit.end()..]
                            .chars()
                            .next()
                            .is_some_and(char::is_alphanumeric))
                {
                    continue;
                }
                spans.push((hit.start(), hit.end()));
            }
        }
        spans.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (start, end) in spans {
            if let Some(last) = merged.last_mut().filter(|last| start < last.1) {
                last.1 = last.1.max(end);
            } else {
                merged.push((start, end));
            }
        }
        merged
    };
    let apply = |text: &str, spans: Vec<(usize, usize)>| {
        let mut result = text.to_owned();
        for (start, end) in spans.into_iter().rev() {
            result.replace_range(start..end, "[redacted]");
        }
        result
    };
    // Both policies read the original text. When a secret and a private word are both
    // present their spans cannot be combined from the redactor's output, so the whole
    // string is withheld rather than letting one replacement break the other's match.
    let mask = |text: &str| {
        let redacted = pg_worker_core::redact::redact(text);
        let own = word_spans(text);
        if own.is_empty() {
            let spans = word_spans(&redacted);
            apply(&redacted, spans)
        } else if redacted == text {
            apply(text, own)
        } else {
            "[redacted]".to_owned()
        }
    };
    // An item key is withheld whole when the word list or the redactor changes it or its
    // project part, and when it already holds a mask: no part of such a key is kept.
    let mask_item = |key: &str| {
        let project = key.split_once(':').map_or(key, |parts| parts.0);
        if mask(key) != key || mask(project) != project || holds_mask(key) {
            "[redacted]".to_owned()
        } else {
            key.to_owned()
        }
    };
    for host in data["hosts"].as_array_mut().into_iter().flatten() {
        if patterns.is_none() {
            *host = unavailable("[redacted]", "scrub_words_unavailable");
            continue;
        }
        if let Some(name) = host["host"].as_str() {
            host["host"] = json!(mask(name));
        }
        for disk in host["disks"].as_array_mut().into_iter().flatten() {
            if let Some(name) = disk["name"].as_str() {
                disk["name"] = json!(mask(name));
            }
        }
        for row in host["agents"].as_array_mut().into_iter().flatten() {
            for (key, value) in row
                .as_object_mut()
                .into_iter()
                .flat_map(|row| row.iter_mut())
            {
                if let Some(text) = value.as_str() {
                    *value = json!(if key == "item" {
                        mask_item(text)
                    } else {
                        mask(text)
                    });
                }
            }
        }
    }
}
pub(super) fn schema() -> Value {
    serde_json::from_str(include_str!(
        "../../../src/plangraph/web/agents_schema.json"
    ))
    .expect("schema")
}
fn listed(schema: &Value, key: &str, text: &str) -> bool {
    schema[key]
        .as_array()
        .into_iter()
        .flatten()
        .any(|v| v.as_str() == Some(text))
}
/// Rows whose data is older than this are marked stale.
pub(super) const STALE_S: i64 = 900;

pub(super) fn unavailable(host: &str, reason: &str) -> Value {
    json!({"host":host,"readable":false,"reason":reason,"agents":[],
        "failed_sources":[],"collected_at":null,"stale":false})
}
/// Keep only the schema's pairs of a source and its reason: nothing else about a source is
/// published.
pub(super) fn failed_sources(entry: &Value) -> Value {
    let schema = schema();
    entry["failed_sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|failed| {
            let source = failed["source"].as_str()?;
            let reason = failed["reason"].as_str()?;
            listed(&schema["failed_sources"], source, reason)
                .then(|| json!({"source":source,"reason":reason}))
        })
        .collect()
}
fn flag<'a>(flags: &'a Value, name: &str) -> Option<&'a str> {
    let flags = flags.as_array()?;
    let at = flags.iter().position(|v| v == name)?;
    flags.get(at + 1)?.as_str()
}
pub(super) fn epoch(stamp: &Value) -> Option<f64> {
    stamp.as_f64().or_else(|| {
        let text = stamp.as_str()?;
        text.parse::<f64>().ok().or_else(|| {
            chrono::DateTime::parse_from_rfc3339(text)
                .ok()
                .map(|time| time.timestamp_millis() as f64 / 1000.0)
        })
    })
}
/// `now` marks a source record, whose aliases are resolved; `None` re-projects a row.
pub(super) fn project(
    source: &Value,
    host: &str,
    runtime: Option<&str>,
    now: Option<f64>,
) -> Value {
    let schema = schema();
    let mut row = json!({});
    for key in ["fields", "data_fields"]
        .into_iter()
        .flat_map(|list| schema[list].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
    {
        let value = &source[key];
        row[key] = if value.is_string() || value.is_number() || value.is_boolean() {
            value.clone()
        } else {
            Value::Null
        };
    }
    row["host"] = json!(host);
    row["runtime"] = json!(runtime.or_else(|| source["runtime"]
        .as_str()
        .filter(|s| listed(&schema, "runtimes", s))));
    if let Some(now) = now {
        let first = |keys: &[&str]| {
            keys.iter()
                .filter_map(|key| source[*key].as_str())
                .find(|text| !text.is_empty())
        };
        row["name"] = json!(first(&[
            "name",
            "fleet_session_name",
            "run_id",
            "daemonShort"
        ]));
        row["item"] =
            json!(first(&["item", "item_key"]).or_else(|| source["item_keys"][0].as_str()));
        row["model"] = json!(first(&["served_model"])
            .filter(|model| *model != "unwitnessed")
            .or_else(|| first(&["requested_model", "model"]))
            .or_else(|| flag(&source["respawnFlags"], "--model")));
        row["state"] = json!(source.get("state").unwrap_or(&source["status"]).as_str());
        let started = source
            .get("started")
            .or_else(|| source.get("launched_ts"))
            .unwrap_or(&source["createdAt"]);
        row["age_s"] = json!(epoch(started)
            .filter(|s| s.is_finite() && *s <= now)
            .map(|s| now - s));
    }
    // A masked item says nothing about its project: what the row already says of it stays.
    let item = row["item"].as_str();
    if !item.is_some_and(holds_mask) {
        let project = item.and_then(|item| item.split_once(':'));
        row["project"] = json!(project.map(|parts| parts.0.to_owned()));
    }
    row
}
/// Whether a text already holds the mask of the word list or of the redactor.
fn holds_mask(text: &str) -> bool {
    text.to_ascii_lowercase().contains("[redacted]")
}
/// Disks in the schema's shape: a name, its numbers, the watched mark and why it was not read.
fn disks(found: &Value) -> Value {
    let schema = schema();
    let Some(rows) = found.as_array() else {
        return Value::Null;
    };
    rows.iter()
        .filter(|row| row["name"].is_string())
        .map(|row| {
            let number = |key: &str| row[key].as_f64();
            let reason = row["reason"]
                .as_str()
                .filter(|reason| listed(&schema, "disk_reasons", reason));
            json!({"name":row["name"],"used_gb":number("used_gb"),"free_gb":number("free_gb"),
                "total_gb":number("total_gb"),"watched":row["watched"] == true,"reason":reason})
        })
        .collect()
}
/// The stored and published form of an inventory: known fields only, in their own shapes.
pub(super) fn project_view(data: &Value) -> Value {
    let hosts: Vec<_> = data["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let host = entry["host"].as_str().unwrap_or("unknown");
            let readable = entry["readable"] == true && entry["agents"].is_array();
            let collected = entry["collected_at"].as_str().filter(|s| valid_stamp(s));
            let mut view = if readable {
                json!({"host":host,"readable":true,"reason":null})
            } else {
                unavailable(host, &kept_reason(entry))
            };
            // An unavailable host keeps rows only as dated last good data.
            view["agents"] = entry["agents"]
                .as_array()
                .filter(|_| readable || collected.is_some())
                .into_iter()
                .flatten()
                .map(|r| project(r, host, None, None))
                .collect();
            view["failed_sources"] = failed_sources(entry);
            view["collected_at"] = json!(collected);
            view["stale"] = json!(entry["stale"] == true);
            view["last_contact_at"] =
                json!(entry["last_contact_at"].as_str().filter(|s| valid_stamp(s)));
            view["resources"] = entry["resources"].clone();
            view["disks"] = disks(&entry["disks"]);
            keep_drive(&mut view, entry);
            view
        })
        .collect();
    let mut view = json!({"generated_at":data["generated_at"].as_str().filter(|s| valid_stamp(s)),
        "hosts":hosts});
    complete(&mut view);
    view
}
/// Give `to` the drive, as `D:`, that limits the disk of the Linux inside Windows that `from`
/// describes; anything else is no drive.
pub(super) fn keep_drive(to: &mut Value, from: &Value) {
    if let Some(drive) = from["limited_by_drive"].as_str() {
        if matches!(drive.as_bytes(), [b'A'..=b'Z', b':']) {
            to["limited_by_drive"] = json!(drive);
        }
    }
}
/// The numbers of the schema's resources; a missing, negative or non-numeric one is null.
pub(super) fn resources(found: &Value) -> Value {
    let schema = schema();
    let shape = schema["resource_fields"].as_object().into_iter().flatten();
    Value::Object(
        shape
            .map(|(name, fields)| {
                let numbers = fields
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|field| {
                        let number = &found[name.as_str()][field];
                        let known = number.as_f64().is_some_and(|n| n >= 0.0);
                        (field.to_owned(), known.then(|| number.clone()).into())
                    })
                    .collect();
                (name.clone(), Value::Object(numbers))
            })
            .collect(),
    )
}
/// Give every entry the whole per-host form that the web interface reads.
pub(super) fn complete(data: &mut Value) {
    for entry in data["hosts"].as_array_mut().into_iter().flatten() {
        entry["host_id"] = entry["host"].clone();
        entry["last_contact_at"] = entry["last_contact_at"].clone();
        entry["resources"] = resources(&entry["resources"]);
        entry["disks"] = disks(&entry["disks"]);
    }
}
/// The failed source that names a broken host configuration.
pub(super) const HOST_CONFIG: &str = "host-config";

/// Whether this entry was listed without a usable host configuration.
pub(super) fn config_broken(entry: &Value) -> bool {
    entry["failed_sources"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|failed| failed["source"] == HOST_CONFIG)
}

/// Mark each host and its rows by the age of their data at `now`; data that no configuration
/// covers is stale at any age.
pub(super) fn mark_stale(data: &mut Value, now: f64) {
    for entry in data["hosts"].as_array_mut().into_iter().flatten() {
        let collected = entry["collected_at"].clone();
        let old =
            !collected.is_null() && epoch(&collected).is_none_or(|at| now - at > STALE_S as f64);
        let stale = old || config_broken(entry);
        entry["stale"] = json!(stale);
        for row in entry["agents"].as_array_mut().into_iter().flatten() {
            row["collected_at"] = collected.clone();
            row["stale"] = json!(stale);
        }
    }
}
/// The collector's own timestamp shape; anything else is dropped, never published.
fn valid_stamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 20
        && bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            10 => *b == b'T',
            13 | 16 => *b == b':',
            19 => *b == b'Z',
            _ => b.is_ascii_digit(),
        })
}
/// An unavailable host keeps its reason only when the shared schema allowlists it.
fn kept_reason(entry: &Value) -> String {
    let reason = entry["reason"].as_str().unwrap_or("");
    if listed(&schema(), "reasons", reason) {
        reason.to_owned()
    } else {
        "unreadable".to_owned()
    }
}
#[cfg(test)]
#[path = "agent_view_projection_tests.rs"]
mod tests;
