//! Drive the overdue-merge alarm from a fixture batch and keeper snapshot.
use super::{evaluate, merged_open::ID, Context, Observation};
use crate::oversight::{
    config::{Config, BUILTIN},
    probe::{CommandOutput, Disk, FileRead, Metadata, Probe},
    probe_fake::FakeProbe,
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const NOW: i64 = 1_800_000_000;
const BATCH: &str = "/fixture/.local/state/pg-reconcile-merged/watch.json";

/// The files of the fixture computer and the keeper's snapshot, if it answers.
struct Source {
    files: FakeProbe,
    snapshot: Option<Value>,
}

impl Probe for Source {
    fn file_chunk(
        &self,
        path: &Path,
        expected: Option<(u64, u64)>,
        offset: u64,
    ) -> std::io::Result<Option<FileRead>> {
        self.files.file_chunk(path, expected, offset)
    }
    fn stat(&self, path: &Path) -> Result<Option<Metadata>, String> {
        // The batch and its time must come from the one handle that read it.
        assert_ne!(path, Path::new(BATCH));
        self.files.stat(path)
    }
    fn list_dir(&self, path: &Path) -> Result<Vec<PathBuf>, String> {
        self.files.list_dir(path)
    }
    fn run_within(
        &self,
        program: &str,
        args: &[&str],
        limit: Duration,
    ) -> Result<CommandOutput, String> {
        self.files.run_within(program, args, limit)
    }
    fn keeper_view(&self, path: &str, _: Duration) -> Result<Vec<u8>, String> {
        self.http_get(path, true)
    }
    fn statvfs(&self, path: &Path) -> Result<Disk, String> {
        self.files.statvfs(path)
    }
    fn http_get(&self, path: &str, authenticated: bool) -> Result<Vec<u8>, String> {
        assert_eq!((path, authenticated), ("v1/snapshot?fmt=json", true));
        let snapshot = self.snapshot.as_ref().ok_or("keeper request failed")?;
        Ok(snapshot.to_string().into_bytes())
    }
}

/// One merged key that reached main `age` seconds ago and has the given state now.
fn source(age: i64, state: &str) -> Source {
    let at = chrono::DateTime::from_timestamp(NOW - age, 0).unwrap();
    let batch = json!({
        "merged_open":[{"key":"demo:A", "pr":7, "merged_at":at.to_rfc3339()}],
        "merged_open_unread":[],
    });
    written(
        &batch.to_string(),
        NOW - 60,
        json!({"items":[{"key":"demo:A","state":state}]}),
    )
}

fn written(batch: &str, at: i64, snapshot: Value) -> Source {
    let mut files = FakeProbe::default();
    files.file(BATCH, 1, at, batch);
    Source {
        files,
        snapshot: Some(snapshot),
    }
}

fn observe(source: &Source) -> Observation {
    let config = Config::parse(BUILTIN).unwrap();
    evaluate(&Context {
        check: config.check.iter().find(|row| row.id == ID).unwrap(),
        config: &config,
        probe: source,
        env: &Default::default(),
        home: Path::new("/fixture"),
        host: "fixture",
        roles: &Default::default(),
        prior: Value::Null,
        now: NOW,
        heartbeat_age: None,
    })
    .unwrap()
}

/// The alarm starts at two hours, not a minute earlier, in each of the three unfinished states.
#[test]
fn a_merged_key_alarms_after_two_hours() {
    let early = observe(&source(2 * 3600 - 60, "open"));
    assert!(early.signals.is_empty() && early.complete);
    for state in ["open", "claimed", "in_review"] {
        let due = observe(&source(2 * 3600, state));
        assert!(due.complete && due.blind.is_none());
        assert_eq!(due.signals.len(), 1);
        assert_eq!(due.signals[0].subject, "demo:A");
        assert_eq!(
            due.signals[0].summary,
            format!(
                "demo:A is still {state} although pull request #7 has been on main for 2 h 00 min"
            )
        );
    }
}

/// A key that closed after the batch was written is no alarm.
#[test]
fn a_closed_key_does_not_alarm() {
    let closed = observe(&source(5 * 3600, "done"));
    assert!(closed.signals.is_empty() && closed.complete && closed.blind.is_none());
}

/// Every source that cannot be read is said to be unreadable, never taken as no problem.
#[test]
fn an_unreadable_source_is_reported_as_unreadable() {
    let mut no_snapshot = source(3 * 3600, "open");
    no_snapshot.snapshot = None;
    let mut missing_item = source(3 * 3600, "open");
    missing_item.snapshot = Some(json!({"items":[]}));
    let empty = json!({"items":[]});
    let cases = [
        Source {
            files: FakeProbe::default(),
            snapshot: Some(empty.clone()),
        },
        written("not json", NOW, empty.clone()),
        written(r#"{"merged_open":null}"#, NOW, empty.clone()),
        written(
            r#"{"merged_open":[],"merged_open_unread":["demo:B"]}"#,
            NOW,
            empty.clone(),
        ),
        written(
            r#"{"merged_open":[{"key":"demo:A","pr":7,"merged_at":"soon"}],"merged_open_unread":[]}"#,
            NOW,
            empty.clone(),
        ),
        written(
            r#"{"merged_open":[],"merged_open_unread":[]}"#,
            NOW - 4 * 3600,
            empty.clone(),
        ),
        written(
            r#"{"merged_open":[{"key":"demo:A","pr":7,"merged_at":"2026-01-02T03:04:05+00:00"}],"merged_open_unread":[]}"#,
            NOW - 4 * 3600,
            json!({"items":[{"key":"demo:A","state":"open"}]}),
        ),
        Source {
            snapshot: None,
            ..written(r#"{"merged_open":[],"merged_open_unread":[]}"#, NOW, empty)
        },
        no_snapshot,
        missing_item,
    ];
    for (number, case) in cases.iter().enumerate() {
        let seen = observe(case);
        assert!(!seen.complete, "case {number}");
        let reason = seen.blind.unwrap_or_default();
        assert!(
            reason.starts_with("unreadable: "),
            "case {number}: {reason}"
        );
        assert!(seen.signals.is_empty(), "case {number}");
    }
}
