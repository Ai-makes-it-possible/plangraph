use super::*;
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::probe::Probe;
use crate::oversight::probe_fake::FakeProbe;
use serde_json::{json, Value};
use std::collections::BTreeSet;

const NOW: i64 = 1_700_000_000;
const HOUR: i64 = 3600;

#[derive(Default)]
struct Keeper {
    items: Vec<Value>,
    posted: Vec<(String, String)>,
    created: usize,
}

impl Incidents for Keeper {
    fn items(&mut self) -> Result<Vec<Value>, String> {
        Ok(self.items.clone())
    }

    fn incident(&mut self, key: &str, text: &str) -> Result<(), String> {
        self.posted.push((key.into(), text.into()));
        let item = self.items.iter_mut().find(|item| item["key"] == key);
        let item = item.ok_or("unknown item")?;
        match &mut item["incidents"] {
            Value::Array(rows) => rows.push(json!({ "text": text })),
            other => *other = json!([{ "text": text }]),
        }
        Ok(())
    }
}

/// A host whose spawner refused every review run of the last thirty hours.
fn host(runs: &[(i64, &str)]) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".local/state/plangraph/runs");
    std::fs::create_dir_all(&root).unwrap();
    for (index, (at, status)) in runs.iter().enumerate() {
        record(&root, index, *at, status);
    }
    home
}

fn record(root: &std::path::Path, index: usize, at: i64, status: &str) {
    let dir = root.join(format!("run-{index}"));
    std::fs::create_dir_all(&dir).unwrap();
    let row = json!({"run_id": format!("run-{index}"), "role":"review", "status":status,
        "reason": (status != "completed").then_some("no_review_leg: all legs refused"),
        "ended": at, "chosen_leg": {"id":"leg-a"}});
    std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
}

fn refused(now: i64) -> Vec<(i64, &'static str)> {
    (0..=30)
        .map(|hour| (now - hour * HOUR, "refused"))
        .collect()
}

fn pass(home: &std::path::Path, keeper: &mut Keeper, prior: Value, now: i64) -> Observation {
    let config = Config::parse(BUILTIN).unwrap();
    let check = config.check.iter().find(|row| row.id == ID).unwrap();
    let probe = FakeProbe::default();
    let env = Default::default();
    let roles = BTreeSet::new();
    let ctx = Context {
        check,
        config: &config,
        probe: &probe as &dyn Probe,
        env: &env,
        home,
        host: "build",
        roles: &roles,
        prior,
        now,
        heartbeat_age: None,
    };
    evaluate_with(&ctx, keeper, Default::default()).unwrap()
}

fn owner() -> Value {
    json!({"key":"plangraph:FIX-REVIEWS", "state":"open",
        "description":"Friction-Signature: no_review_leg"})
}

#[test]
fn a_day_of_refusals_opens_one_incident_and_a_success_ends_it() {
    let home = host(&refused(NOW));
    let mut keeper = Keeper {
        items: vec![owner()],
        ..Default::default()
    };
    let first = pass(home.path(), &mut keeper, Value::Null, NOW);
    assert_eq!(first.signals.len(), 1, "{:?}", first.blind);
    let signal = &first.signals[0];
    assert_eq!(signal.evidence["unit"], "spawner:review");
    assert_eq!(signal.evidence["host"], "build");
    assert_eq!(signal.evidence["cause"], "no_review_leg");
    assert_eq!(signal.window_count, Some(24));
    assert_eq!(keeper.posted.len(), 1);
    let (key, text) = &keeper.posted[0];
    assert_eq!(key, "plangraph:FIX-REVIEWS");
    for part in ["spawner:review", "build", "no_review_leg", "24"] {
        assert!(text.contains(part), "{part}: {text}");
    }

    // A second day of the same failure, also after the check lost its own state.
    let later = NOW + 24 * HOUR;
    let root = home.path().join(".local/state/plangraph/runs");
    for hour in 1..=24 {
        record(&root, 100 + hour, NOW + hour as i64 * HOUR, "refused");
    }
    let second = pass(home.path(), &mut keeper, first.data.clone(), later);
    assert_eq!(second.signals.len(), 1);
    assert_eq!(second.signals[0].subject, signal.subject);
    pass(home.path(), &mut keeper, Value::Null, later);
    assert_eq!(keeper.posted.len(), 1);

    record(&root, 200, later + 60, "completed");
    let ended = pass(home.path(), &mut keeper, second.data, later + 120);
    assert!(ended.signals.is_empty() && ended.blind.is_none());
    assert_eq!(keeper.posted.len(), 2);
    assert!(keeper.posted[1].1.starts_with("Always failing ended "));
    assert_eq!(ended.data, json!({}));
}

#[test]
fn few_young_or_interrupted_failures_open_nothing() {
    let few: Vec<_> = vec![
        (NOW - 30 * HOUR, "refused"),
        (NOW - 2 * HOUR, "refused"),
        (NOW - HOUR, "refused"),
        (NOW, "refused"),
    ];
    let young: Vec<_> = (0..10).map(|hour| (NOW - hour * HOUR, "refused")).collect();
    let mut interrupted = refused(NOW);
    interrupted.push((NOW - 5 * HOUR - 1, "completed"));
    for runs in [few, young, interrupted] {
        let home = host(&runs);
        let mut keeper = Keeper::default();
        let seen = pass(home.path(), &mut keeper, Value::Null, NOW);
        assert!(seen.signals.is_empty(), "{runs:?}");
    }
}

#[test]
fn a_group_without_an_owner_is_a_finding_and_never_a_new_item() {
    let home = host(&refused(NOW));
    let mut keeper = Keeper {
        items: vec![json!({"key":"plangraph:OTHER", "state":"open"})],
        ..Default::default()
    };
    let seen = pass(home.path(), &mut keeper, Value::Null, NOW);
    assert_eq!(seen.signals.len(), 1);
    assert!(keeper.posted.is_empty());
    assert_eq!(keeper.created, 0);
}

#[test]
fn a_stopped_unit_opens_nothing() {
    let runs: Vec<_> = (0..=30)
        .map(|hour| Run::failed("pg-x.service", NOW - hour * HOUR, "boom"))
        .collect();
    let stopped = BTreeSet::from(["pg-x.service".to_owned()]);
    assert!(advance(Default::default(), &runs, &stopped, NOW).is_empty());
    assert_eq!(
        advance(Default::default(), &runs, &Default::default(), NOW).len(),
        1
    );
}

#[test]
fn a_dry_run_counts_for_nothing_and_a_damaged_record_is_named() {
    let home = host(&[]);
    let root = home.path().join(".local/state/plangraph/runs");
    for hour in 0..=30 {
        let dir = root.join(format!("run-dry-{hour}"));
        std::fs::create_dir_all(&dir).unwrap();
        let row = json!({"run_id": format!("dry-{hour}"), "role":"review", "status":"refused",
            "dry_run":true, "ended": NOW - hour * HOUR});
        std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
    }
    let dir = root.join("run-damaged");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("record.json"), "{").unwrap();
    // A refusal recorded without an end is dated by its start, not reported as unreadable.
    let dir = root.join("run-no-end");
    std::fs::create_dir_all(&dir).unwrap();
    let row = json!({"run_id":"no-end", "role":"review", "status":"refused",
        "started": NOW - HOUR, "ended": null});
    std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
    let mut keeper = Keeper::default();
    let seen = pass(home.path(), &mut keeper, Value::Null, NOW);
    assert!(seen.signals.is_empty());
    let blind = seen.blind.unwrap();
    assert!(
        blind.contains("unreadable") && !blind.contains("no time"),
        "{blind}"
    );
}

#[test]
fn a_clean_exit_that_reports_a_refusal_or_no_effect_is_a_failure() {
    let cause = |row: Value| records::reported(&row);
    assert_eq!(
        cause(json!({"alarm":true,"freed_bytes":0,"error":null})),
        Some("alarm without effect".into())
    );
    assert_eq!(
        cause(json!({"alarm":true,"freed_bytes":7,"error":null})),
        None
    );
    assert_eq!(
        cause(json!({"error":"publish refused"})),
        Some("publish refused".into())
    );
    assert_eq!(
        cause(json!({"decision":"refused","reason":"no_item"})),
        Some("no_item".into())
    );
    let routine =
        json!({"decision":"refused","reason":"ram","refusals":["ram"],"routine_reasons":["ram"]});
    assert_eq!(cause(routine), None);
    assert_eq!(
        cause(json!({"error":true,"reason":"x","dry_run":true})),
        None
    );
}
