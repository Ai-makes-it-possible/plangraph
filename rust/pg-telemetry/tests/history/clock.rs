//! The fixture writes its times as offsets from one base second: `{-60}` is a stamp, `{e-60}` the
//! same moment in epoch seconds. Reports are compared with the offsets put back.
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};

/// The stamp of an offset from the base.
pub fn stamp(base: DateTime<Utc>, offset: i64) -> String {
    (base + chrono::Duration::seconds(offset)).to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Replace every placeholder of a fixture value.
pub fn fill(value: &str, base: DateTime<Utc>) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let (inner, after) = tail.split_once('}').expect("a closed placeholder");
        match inner.strip_prefix('e') {
            Some(offset) => {
                let at = base.timestamp() + offset.parse::<i64>().unwrap();
                out.push_str(&at.to_string());
            }
            None => out.push_str(&stamp(base, inner.parse().unwrap())),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Put offsets back: known stamps become placeholders and ages lose the time the run itself took.
pub fn normalize(value: &mut Value, base: DateTime<Utc>, drift: i64, offsets: &[i64]) {
    match value {
        Value::String(text) => {
            if let Some(offset) = offsets.iter().find(|offset| stamp(base, **offset) == *text) {
                *text = format!("{{{offset:+}}}");
            }
        }
        Value::Array(rows) => {
            for row in rows {
                normalize(row, base, drift, offsets);
            }
        }
        Value::Object(map) => {
            for (name, entry) in map {
                match entry.as_i64() {
                    Some(age) if name.ends_with("age_s") => *entry = json!(age - drift),
                    _ => normalize(entry, base, drift, offsets),
                }
            }
        }
        _ => {}
    }
}

/// The offsets the reports can echo back as stamps.
pub const ECHOED: [i64; 4] = [-10000, -8000, 600, 1200];
