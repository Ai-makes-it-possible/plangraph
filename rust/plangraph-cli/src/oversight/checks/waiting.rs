//! Keeper work that waits: server alarms, overdue questions and unproven operator steps.
use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use chrono::DateTime;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

pub(super) const ID: &str = "keeper.waiting";
const SNAPSHOT: &str = "v1/snapshot?fmt=json&open=1&fields=kind,state,operator,priority,description,depends_on,owner,updated_at,created_at&blocks=items";
const INBOX_WINDOW: i64 = 72 * 3600;
const STALE_STEP: i64 = 86_400;

type Rule = fn(&[Value], i64) -> Vec<Signal>;

/// Read the three keeper views; a failed view keeps its earlier findings open.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let sources: [(&str, &str, Rule); 3] = [
        ("v1/alarms", "alarms", alarms),
        ("v1/questions?state=open", "questions", questions),
        (SNAPSHOT, "items", items),
    ];
    let (mut signals, mut failed) = (Vec::new(), Vec::new());
    for (path, field, rule) in sources {
        match read(ctx, path, field) {
            Ok(rows) => signals.extend(rule(&rows, ctx.now)),
            Err(error) => failed.push(format!("{field}: {error}")),
        }
    }
    let blind = (!failed.is_empty()).then(|| failed.join("; "));
    Ok(Observation {
        signals,
        data: Value::Null,
        complete: blind.is_none(),
        blind,
    })
}

/// Read one authenticated keeper list and refuse a partial answer.
fn read(ctx: &Context<'_>, path: &str, field: &str) -> Result<Vec<Value>, String> {
    let body = ctx.probe.http_get(path, true)?;
    let mut value: Value = serde_json::from_slice(&body).map_err(|_| "invalid keeper answer")?;
    if let Some(error) = value["error"].as_str() {
        return Err(error.into());
    }
    match value[field].take() {
        Value::Array(rows) => Ok(rows),
        _ => Err(format!("keeper answer has no {field}")),
    }
}

/// Carry one keeper condition under a stable `kind:key` subject.
fn signal(kind: &str, key: &str, text: &str) -> Signal {
    let mut signal = Signal::new(&format!("{kind}:{key}"), Severity::Warn, text);
    signal.evidence = json!({"kind": kind, "key": key});
    signal
}

/// Forward stalled, merged-open and projector alarms; skip the retired digest's own rows.
fn alarms(rows: &[Value], _: i64) -> Vec<Signal> {
    rows.iter()
        .filter(|row| {
            !row["workflow_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("oversight"))
        })
        .map(|row| {
            let kind = row["kind"].as_str().unwrap_or("alarm");
            let key = row["key"].as_str().unwrap_or("");
            let detail = row["detail"].as_str().unwrap_or("");
            signal(kind, key, &format!("{kind} {key}: {detail}"))
        })
        .collect()
}

/// Report open questions whose deadline is past.
fn questions(rows: &[Value], now: i64) -> Vec<Signal> {
    rows.iter()
        .filter(|row| age(&row["deadline"], now).is_some_and(|age| age > 0))
        .map(|row| {
            let key = row["key"].as_str().unwrap_or("");
            let deadline = row["deadline"].as_str().unwrap_or("");
            signal(
                "question_overdue",
                key,
                &format!("question {key} is open past its deadline {deadline}"),
            )
        })
        .collect()
}

/// Report operator items left waiting and operator steps that are unsafe or stale.
fn items(rows: &[Value], now: i64) -> Vec<Signal> {
    let by_key: BTreeMap<&str, &Value> = rows
        .iter()
        .filter(|item| !matches!(item["state"].as_str(), Some("done" | "closed")))
        .filter_map(|item| Some((item["key"].as_str()?, item)))
        .collect();
    let mut successors: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (key, item) in &by_key {
        for source in item["depends_on"].as_array().into_iter().flatten() {
            if let Some(source) = source.as_str() {
                successors.entry(source).or_default().push(key);
            }
        }
    }
    let mut signals = Vec::new();
    for (&key, item) in &by_key {
        let kind = item["kind"].as_str().unwrap_or("");
        let operator = truthy(&item["operator"]);
        let stamp = item["updated_at"]
            .as_str()
            .map_or(&item["created_at"], |_| &item["updated_at"]);
        let waited = age(stamp, now);
        if (operator || matches!(kind, "question" | "decision" | "operator_task"))
            && waited.is_some_and(|age| age > INBOX_WINDOW)
        {
            let since = stamp.as_str().unwrap_or("");
            signals.push(signal(
                "inbox_overdue",
                key,
                &format!("operator item {key} ({kind}) waiting since {since}"),
            ));
        }
        if !operator && kind != "operator_task" {
            continue;
        }
        let text = item["description"].as_str().unwrap_or("");
        for (rule, problem) in step_faults(text) {
            signals.push(signal(rule, key, &format!("operator step {key} {problem}")));
        }
        if kind == "operator_task" && waited.is_some_and(|age| age >= STALE_STEP) {
            if let Some((priority_key, owner)) = gated(key, &successors, &by_key) {
                signals.push(signal(
                    "operator_step_stale",
                    key,
                    &format!("operator {key} gates {priority_key} owner {owner}"),
                ));
            }
        }
    }
    signals
}

/// Name the highest-priority (9 or more) open item that waits on `key`.
fn gated(
    key: &str,
    successors: &BTreeMap<&str, Vec<&str>>,
    items: &BTreeMap<&str, &Value>,
) -> Option<(String, String)> {
    let mut seen = BTreeSet::from([key]);
    let mut todo = successors.get(key).cloned().unwrap_or_default();
    let mut found: Vec<(i64, &str)> = Vec::new();
    while let Some(next) = todo.pop() {
        if !seen.insert(next) {
            continue;
        }
        let priority = items[next]["priority"].as_i64().unwrap_or(0);
        if priority >= 9 {
            found.push((-priority, next));
        }
        todo.extend(successors.get(next).into_iter().flatten());
    }
    let (_, first) = found.into_iter().min()?;
    let owner = items[first]["owner"].as_str().unwrap_or("unknown");
    Some((first.into(), owner.into()))
}

/// Check the proof line and the wrong-host guard of the commands an item asks for.
fn step_faults(text: &str) -> Vec<(&'static str, String)> {
    static TESTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^tested:[ \t]+\S+[ \t]+\S[^\n]*$").expect("valid proof pattern")
    });
    static HOST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^host:[ \t]+(\S+)[ \t]*$").expect("valid host pattern"));
    let (blocks, metadata) = step_parts(text);
    let mut faults = Vec::new();
    if !blocks.is_empty() && !TESTED.is_match(&metadata) {
        faults.push(("operator_step_untested", "lacks host probe evidence".into()));
    }
    if let Some(found) = HOST.captures(&metadata) {
        let host = &found[1];
        let guarded = blocks.first().is_some_and(|(shell, body)| {
            guard(host, shell).is_some_and(|(opening, closing)| {
                body.starts_with(&opening) && body.trim_end().ends_with(&format!("\n{closing}"))
            })
        });
        if !guarded {
            faults.push(("operator_step_no_guard", format!("lacks guard for {host}")));
        }
    }
    faults
}

/// The exact opening and closing lines that keep a step off the wrong host.
fn guard(host: &str, shell: &str) -> Option<(String, &'static str)> {
    let valid = !host.is_empty()
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c));
    let message = format!("WRONG HOST: run this on {host}");
    match shell {
        "sh" if valid => Some((
            format!("if [ \"$(hostname -s)\" != \"{host}\" ]; then\n  echo \"{message}\"\nelse\n"),
            "fi",
        )),
        "pwsh" if valid => Some((
            format!(
                "if ($env:COMPUTERNAME -cne \"{host}\") {{\n  Write-Output \"{message}\"\n}} else {{\n"
            ),
            "}",
        )),
        _ => None,
    }
}

/// Split fenced commands and prompt lines from the metadata around them.
fn step_parts(text: &str) -> (Vec<(String, String)>, String) {
    let (mut blocks, mut outside) = (Vec::new(), Vec::new());
    let mut current: Option<(char, String, String)> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let fence = trimmed
            .chars()
            .next()
            .filter(|c| matches!(c, '`' | '~'))
            .filter(|&c| trimmed.chars().take_while(|&next| next == c).count() >= 3);
        match (fence, current.take()) {
            (Some(mark), None) => {
                let shell = trimmed.trim_start_matches(mark).trim().to_owned();
                current = Some((mark, shell, String::new()));
            }
            (Some(mark), Some((open, shell, body))) if mark == open => blocks.push((shell, body)),
            (Some(_), open) => current = open,
            (None, Some((mark, shell, mut body))) => {
                body.push_str(line);
                body.push('\n');
                current = Some((mark, shell, body));
            }
            (None, None) => {
                outside.push(line);
                if let Some(command) = line.strip_prefix("$ ").or(line.strip_prefix("! ")) {
                    blocks.push((String::new(), format!("{command}\n")));
                }
            }
        }
    }
    if let Some((_, shell, body)) = current {
        blocks.push((shell, body));
    }
    (blocks, outside.join("\n"))
}

/// Whole seconds since an RFC 3339 stamp; `None` when it is absent or unreadable.
fn age(stamp: &Value, now: i64) -> Option<i64> {
    DateTime::parse_from_rfc3339(stamp.as_str()?)
        .ok()
        .map(|at| now - at.timestamp())
}

/// The keeper stores flags as booleans or as 0 and 1.
fn truthy(value: &Value) -> bool {
    value.as_bool() == Some(true) || value.as_i64().is_some_and(|number| number != 0)
}

#[cfg(test)]
#[path = "waiting_tests.rs"]
mod tests;
