//! The model catalog's limits say when they were measured and how to measure them again, and no
//! other value of the catalog holds a date.
use pg_worker_core::usage_evidence::{is_current, utc_seconds};
use regex::Regex;
use serde_json::{Map, Value};
use std::time::{SystemTime, UNIX_EPOCH};

const CATALOG: &str = "catalog/ai-registry.json";
/// Where a limit older than the evidence limit is read again.
const PROBES: [&str; 4] = [
    "response-headers",
    "vendor-console",
    "vendor-document",
    "operator-decision",
];
const PROVIDER_LIMIT_KEYS: [&str; 8] = [
    "rpm",
    "rpd",
    "tpm",
    "tpd",
    "plan_available",
    "source",
    "measured_at",
    "probe",
];
const CONCURRENCY_KEYS: [&str; 3] = ["limit", "measured_at", "probe"];
/// Keys that exist to hold a citation or a date.
const DATE_KEYS: [&str; 12] = [
    "$comment",
    "comment",
    "source",
    "verified",
    "version",
    "unavailable_until",
    "monthly_cap_source",
    "price_source",
    "price_as_of",
    "prompt_cache_source",
    "accessed",
    "measured_at",
];

/// One limit entry: known keys, a past measurement time, and a probe source once it is old.
fn limit(label: &str, entry: &Value, keys: &[&str], now: i64, errors: &mut Vec<String>) {
    let Some(entry) = entry.as_object() else {
        errors.push(format!(
            "{label}: a limit must be an object with measured_at"
        ));
        return;
    };
    for key in entry.keys().filter(|key| !keys.contains(&key.as_str())) {
        errors.push(format!("{label}: unknown key {key:?}"));
    }
    let probe = entry.get("probe");
    let known = probe
        .and_then(Value::as_str)
        .is_some_and(|probe| PROBES.contains(&probe));
    if probe.is_some() && !known {
        errors.push(format!("{label}: unknown probe source"));
    }
    match entry
        .get("measured_at")
        .and_then(Value::as_str)
        .and_then(utc_seconds)
    {
        None => errors.push(format!(
            "{label}: no measured_at (a UTC time such as 2027-01-15T08:00:00Z)"
        )),
        Some(at) if at > now => errors.push(format!("{label}: measured_at is in the future")),
        Some(at) if !known && !is_current(Some(at as f64), now as f64) => errors.push(format!(
            "{label}: measured more than 6 h ago and names no probe source"
        )),
        Some(_) => {}
    }
}

/// No date in a key or value outside the citation and date keys.
fn dated(node: &Value, path: &str, date: &Regex, errors: &mut Vec<String>) {
    let mut child = |key: Option<&str>, path: String, value: &Value| {
        if key.is_some_and(|key| date.is_match(key)) {
            errors.push(format!("dated key: {path}"));
        }
        match value.as_str() {
            Some(text) if date.is_match(text) => errors.push(format!("dated value: {path}")),
            Some(_) => {}
            None => dated(value, &path, date, errors),
        }
    };
    match node {
        Value::Object(fields) => {
            for (key, value) in fields {
                if DATE_KEYS.contains(&key.as_str()) {
                    continue;
                }
                let path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                child(Some(key), path, value);
            }
        }
        Value::Array(rows) => {
            for (index, value) in rows.iter().enumerate() {
                child(None, format!("{path}[{index}]"), value);
            }
        }
        _ => {}
    }
}

/// Every problem of the catalog's limits and dates at `now` (Unix seconds).
pub fn check(catalog: &Value, now: i64) -> Vec<String> {
    let mut errors = Vec::new();
    let empty = Map::new();
    for (provider, row) in catalog["providers"].as_object().unwrap_or(&empty) {
        for (model, entry) in row["limits"].as_object().unwrap_or(&empty) {
            let label = format!("providers.{provider}.limits.{model}");
            limit(&label, entry, &PROVIDER_LIMIT_KEYS, now, &mut errors);
        }
    }
    let free = &catalog["policy"]["free_concurrency"];
    for (provider, entry) in free.as_object().unwrap_or(&empty) {
        if provider != "$comment" {
            let label = format!("policy.free_concurrency.{provider}");
            limit(&label, entry, &CONCURRENCY_KEYS, now, &mut errors);
        }
    }
    let date = Regex::new("[0-9]{4}-[0-9]{2}-[0-9]{2}").expect("fixed pattern");
    dated(catalog, "", &date, &mut errors);
    errors
        .into_iter()
        .map(|error| format!("{CATALOG}: {error}"))
        .collect()
}

/// Check the catalog a commit holds; a tree without a catalog has nothing to check.
pub(crate) fn check_revision(head: &str) -> Result<Vec<String>, String> {
    if crate::git(&["ls-tree", "--name-only", head, "--", CATALOG])?.is_empty() {
        return Ok(Vec::new());
    }
    let catalog = serde_json::from_str(&crate::blob(head, CATALOG)?)
        .map_err(|_| format!("{CATALOG}: not valid JSON"))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    Ok(check(&catalog, now as i64))
}
