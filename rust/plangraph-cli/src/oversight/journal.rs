//! Report finding transitions while keeping unchanged rows available in their existing stores.
use super::inbox::Store;
use std::collections::BTreeMap;

pub(super) type Rows = BTreeMap<String, String>;

type Checkpoint = BTreeMap<String, Rows>;

/// Journal transitions since the last published snapshot, including writes by other commands.
pub(super) fn record(
    store: &Store,
    now: i64,
    forced: Option<&str>,
    mut print: impl FnMut(&str),
) -> Result<(), String> {
    use super::inbox::{read_json, write_json};

    let path = store.root.join("finding-journal.json");
    let _lock = crate::atomic::lock(&path).map_err(|error| error.to_string())?;
    let mut saved: Checkpoint = read_json(&path)?.unwrap_or_default();
    let mut current = Checkpoint::new();
    for row in store
        .read()?
        .list("overseer", now)
        .into_iter()
        .filter(|row| row.is_open() && forced.is_none_or(|check| row.check == check))
    {
        current.entry(row.check.clone()).or_default().insert(
            row.id.clone(),
            format!("{} {} {}", row.id, row.severity.label(), row.summary),
        );
    }
    let previous = match forced {
        Some(check) => saved.remove(check).into_iter().flatten().collect(),
        None => std::mem::take(&mut saved).into_values().flatten().collect(),
    };
    let rows = current
        .values()
        .flatten()
        .map(|(id, text)| (id.clone(), text.clone()))
        .collect();
    for line in changes(&previous, &rows, true) {
        print(&line);
    }
    saved.extend(current);
    write_json(&path, &saved)
}

/// Elapsed minutes in a landing alarm are display context. Its head and reason identify changes.
fn stable_text(text: &str) -> (&str, &str) {
    text.split_once(" min ")
        .and_then(|(prefix, reason)| {
            let (head, age) = prefix.rsplit_once(' ')?;
            (head.contains(" ALARM ") && age.bytes().all(|byte| byte.is_ascii_digit()))
                .then_some((head, reason))
        })
        .unwrap_or((text, ""))
}

/// Print new, changed and ended findings and one count of the unchanged rows.
pub(super) fn changes(old: &Rows, new: &Rows, complete: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut unchanged = 0;
    for (key, row) in new {
        match old.get(key) {
            None => lines.push(format!("FINDING new {row}")),
            Some(previous) if stable_text(previous) != stable_text(row) => {
                lines.push(format!("FINDING changed {row}"))
            }
            Some(_) => unchanged += 1,
        }
    }
    if complete {
        for (key, row) in old {
            if !new.contains_key(key) {
                lines.push(format!("FINDING ended {row}"));
            }
        }
    }
    lines.push(format!("FINDINGS unchanged={unchanged}"));
    lines
}

#[cfg(test)]
#[test]
fn repeated_findings_are_counted_and_transitions_are_logged() {
    let first = Rows::from([("a".into(), "error initial".into())]);
    assert_eq!(
        changes(&Rows::new(), &first, true),
        ["FINDING new error initial", "FINDINGS unchanged=0"]
    );
    assert_eq!(changes(&first, &first, true), ["FINDINGS unchanged=1"]);
    assert_eq!(
        changes(&first, &Rows::new(), false),
        ["FINDINGS unchanged=0"]
    );
    let second = Rows::from([
        ("a".into(), "error changed".into()),
        ("b".into(), "error new".into()),
    ]);
    assert_eq!(
        changes(&first, &second, true),
        [
            "FINDING changed error changed",
            "FINDING new error new",
            "FINDINGS unchanged=0"
        ]
    );
    assert_eq!(
        changes(&second, &first, true),
        [
            "FINDING changed error initial",
            "FINDING ended error new",
            "FINDINGS unchanged=0"
        ]
    );
}

/// Timing data alone does not change a landing alarm, while a new reason still does.
#[cfg(test)]
#[test]
fn landing_alarm_age_does_not_change_the_journal_row() {
    let rows = |minutes, reason| {
        Rows::from([(
            "pr".into(),
            format!("pr WARN ALARM head {minutes} min {reason}"),
        )])
    };
    let prior = rows(90, "ready #123");
    assert_eq!(
        changes(&prior, &rows(95, "ready #123"), true),
        ["FINDINGS unchanged=1"]
    );
    assert_eq!(
        changes(&prior, &rows(95, "frozen #123"), true)[0],
        "FINDING changed pr WARN ALARM head 95 min frozen #123"
    );
}

/// External observations survive separate journal runs and acknowledging one does not clear it.
#[cfg(test)]
#[test]
fn journal_persists_external_transitions_and_ignores_acknowledgment() {
    use super::finding::{Severity, Signal};
    use super::inbox::Reading;

    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let pass = |now| {
        let mut lines = Vec::new();
        record(&store, now, None, |line| lines.push(line.to_owned())).unwrap();
        lines
    };
    let observe = |now, open| {
        store
            .edit(|inbox| {
                let reading = Reading {
                    host: "fixture",
                    check: "host-sync",
                    probe: None,
                    dedup: "<check>:<host>:<subject>",
                    to: &["overseer".into()],
                    now,
                    period: 0,
                    clear_after: 1,
                };
                let signals = if open {
                    vec![Signal::new("install", Severity::Warn, "release failed")]
                } else {
                    vec![]
                };
                inbox.observe_with_coverage(&reading, signals, true);
                Ok(())
            })
            .unwrap();
    };
    assert_eq!(pass(1), ["FINDINGS unchanged=0"]);
    observe(2, true);
    assert!(pass(3)[0].starts_with("FINDING new "));
    let id = store.read().unwrap().list("overseer", 3)[0].id.clone();
    store
        .edit(|inbox| inbox.ack(&id, "overseer", 4, Some("fixture"), None, None))
        .unwrap();
    assert_eq!(pass(5), ["FINDINGS unchanged=1"]);
    observe(6, false);
    assert!(pass(7)[0].starts_with("FINDING ended "));
    assert_eq!(pass(8), ["FINDINGS unchanged=0"]);
}
