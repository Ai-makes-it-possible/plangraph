//! Whether the running value is the one of the file, or of the default where the file is silent.
use super::{running::Services, Row};
use regex::Regex;
use std::sync::LazyLock;

static SPAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\d+(?:\.\d+)?)\s*(us|ms|sec|s|min|m|hr|h|days|day|d|w)?").expect("valid")
});

/// Seconds of a span as systemd writes it, such as `1h 30min`; a bare number is itself.
pub(super) fn seconds(text: &str) -> Option<f64> {
    let text = text.trim();
    let mut end = 0;
    let mut total = 0.0;
    for found in SPAN.captures_iter(text) {
        let whole = found.get(0)?;
        if !text[end..whole.start()].trim().is_empty() {
            return None;
        }
        end = whole.end();
        let unit = match found.get(2).map_or("s", |unit| unit.as_str()) {
            "us" => 1e-6,
            "ms" => 1e-3,
            "s" | "sec" => 1.0,
            "m" | "min" => 60.0,
            "h" | "hr" => 3600.0,
            "w" => 604_800.0,
            _ => 86_400.0,
        };
        total += found[1].parse::<f64>().ok()? * unit;
    }
    (end > 0 && text[end..].trim().is_empty()).then_some(total)
}

/// Spans of time are compared by their length, other values as written.
fn same(file: &str, running: &str) -> bool {
    match (seconds(file), seconds(running)) {
        (Some(file), Some(running)) => (file - running).abs() < 1e-9,
        _ => file.trim() == running.trim(),
    }
}

/// Set `in_force` of a row whose running value is read.
pub(super) fn judge(row: &mut Row, property: Option<&str>, services: &Services) {
    let Some(running) = &row.running else {
        return;
    };
    let Some(mut file) = row.value.clone().or_else(|| row.default.clone()) else {
        // Neither the file nor the code gives a value: the publisher's "not set" agrees.
        row.in_force = if running == "not set" { "yes" } else { "no" };
        return;
    };
    if property == Some("OnCalendar") {
        match services.calendar(&file) {
            Some(form) => file = form,
            None => {
                row.reason = Some("the calendar expression could not be compared".into());
                return;
            }
        }
    }
    row.in_force = if same(&file, running) { "yes" } else { "no" };
}

/// Read systemd's scalar properties and each timer entry in a brace-delimited list.
pub(super) fn properties(text: &str) -> std::collections::BTreeMap<String, String> {
    let mut found = std::collections::BTreeMap::<String, String>::new();
    let mut insert = |name: &str, value: &str| {
        found
            .entry(name.into())
            .and_modify(|all| *all = format!("{all}, {value}"))
            .or_insert_with(|| value.into());
    };
    for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
        if let Some(timers) = value.strip_prefix("{ ") {
            for timer in timers.split("} { ") {
                if let Some((key, span)) = timer.split(" ;").next().and_then(|p| p.split_once('='))
                {
                    insert(key, span);
                }
            }
        } else {
            insert(name, value);
        }
    }
    found
}
