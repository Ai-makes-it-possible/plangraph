use super::*;
use serde_json::json;

/// The window includes recent endings and ignores both old and successful short runs.
#[test]
fn writer_short_runs_count_by_reason() {
    let run = |id, ended, status, reason| {
        json!({"run_id": id, "native": true, "role":"implement", "run_kind":"native-codex",
               "ended":ended, "status":status, "reason":reason, "writer_turns":[{}]})
    };
    let now = 10_000;
    let mut rows = vec![
        run("run-a", now, "failed", "disk_low: fixture"),
        run("run-b", now - 30, "failed", "disk_low: other fixture"),
        run("run-old", now - 3601, "failed", "disk_low"),
        run("run-ok", now, "completed", "completed"),
        run("run-queue", now, "failed", "fast_checks_busy"),
    ];
    assert!(early_writers(&rows, now, 3).is_empty());
    rows.push(run("run-c", now - 10, "failed", "disk_low"));
    let hits = early_writers(&rows, now, 3);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].evidence["runs"], json!(["run-a", "run-b", "run-c"]));
}

/// A recorded deadline takes precedence over the default review duration.
#[test]
fn review_checks_active_runs_past_their_deadline() {
    let run = json!({"run_id":"run-review", "role":"review", "status":"waiting",
        "started":1000, "expected_end":1050});
    assert!(review_holds(std::slice::from_ref(&run), 1050, 100).is_empty());
    assert_eq!(review_holds(&[run], 1051, 100)[0].subject, "run-review");
}

/// No-code-train and hand-cut train observations retain the relevant PR numbers.
#[test]
fn provenance_and_landing_age_use_exact_heads() {
    let pulls = [
        Train {
            number: 8,
            head: "built".into(),
            landed: Some(1000),
        },
        Train {
            number: 9,
            head: "hand-cut".into(),
            landed: None,
        },
    ];
    let built = BTreeSet::from(["built".into()]);
    let ready = vec![42];
    assert!(train_age(&pulls, &built, &ready, 1060, 60, 900).is_empty());
    assert!(train_age(&pulls, &built, &[], 1061, 60, 900).is_empty());
    assert_eq!(
        train_age(&pulls, &built, &ready, 1061, 60, 900)[0].evidence["ready_prs"],
        json!([42])
    );
    let alarms = hand_cut(&pulls, &built);
    assert_eq!(alarms.len(), 1);
    assert_eq!(alarms[0].evidence["pr"], 9);
    assert!(hand_cut(&pulls[..1], &built).is_empty());
}

/// Unknown ancestry does not erase the ready heads whose ancestry can be established.
#[test]
fn ready_alpha_uses_forge_ancestry_and_keeps_other_ready_heads() {
    use crate::ci_watch::github::Github;
    use crate::land::waiting::{Status, Waiting};
    use pg_worker_core::git_test_support::command;

    struct Compare(String);
    impl Github for Compare {
        fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!("only compare is used")
        }
        fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
            unreachable!("only compare is used")
        }
        fn log(&mut self, _: u64) -> Result<String, String> {
            unreachable!("only compare is used")
        }
        fn rerun(&mut self, _: u64) -> Result<(), String> {
            unreachable!("only compare is used")
        }
        fn value(&mut self, endpoint: &str) -> Result<Value, String> {
            if endpoint.starts_with(&format!("compare/{}...", self.0)) {
                Ok(json!({"status":"ahead"}))
            } else {
                Err("head is unknown to the forge".into())
            }
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = command(dir.path()).args(args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "alpha"]);
    let alpha = git(&["rev-parse", "HEAD"]);
    let forge_head = "a".repeat(40);
    let rows = vec![
        Waiting::new("b".repeat(40), 0, 1, Status::Ready(3)),
        Waiting::new(alpha.clone(), 0, 1, Status::Ready(2)),
        Waiting::new(forge_head.clone(), 0, 1, Status::Ready(1)),
    ];
    let (found, coverage) =
        sources::ready_in_alpha(dir.path(), &mut Compare(forge_head), &alpha, rows).unwrap();
    assert_eq!(found, [1, 2]);
    assert!(coverage.unwrap().contains("3"));
}

/// A broken run record neither drops valid writer signals nor marks the sample complete.
#[test]
fn corrupt_native_record_keeps_other_writer_observations() {
    use crate::oversight::{config, probe_fake::FakeProbe};
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("runs");
    for (id, record) in [
        ("bad", "{".into()),
        ("valid", json!({"run_id":"run-valid","role":"review","status":"waiting","started":1,"expected_end":2}).to_string()),
    ] {
        std::fs::create_dir_all(state.join(id)).unwrap();
        std::fs::write(state.join(id).join("record.json"), record).unwrap();
    }
    let view = evaluate(&Context {
        check: &config::Check::test(REVIEW_HOLD, 60),
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe: &FakeProbe::default(),
        env: &BTreeMap::from([
            ("PLANGRAPH_SPAWN_STATE".into(), String::new()),
            (
                "PLANGRAPH_STATE_DIR".into(),
                home.path().to_string_lossy().into_owned(),
            ),
        ]),
        home: home.path(),
        host: "fixture",
        roles: &Default::default(),
        prior: Value::Null,
        now: 100,
        heartbeat_age: None,
    })
    .unwrap();
    assert!(!view.complete);
    assert!(view.blind.is_some());
    assert_eq!(view.signals[0].subject, "run-valid");
}

/// The CI threshold is strict and catches runs that land zero items.
#[test]
fn ci_alarms_compare_runs_to_distinct_merged_items() {
    assert!(ci_pressure(&[(1, 2)], &["A".into()], 1).is_empty());
    assert!(ci_pressure(&[], &[], 1).is_empty());
    assert_eq!(
        ci_pressure(&[(1, 2), (2, 1)], &["A".into()], 1)[0].evidence["attempts"],
        3
    );
    assert_eq!(
        ci_pressure(&[(42, 1)], &[], 1)[0].evidence["runs"],
        json!([42])
    );
}

/// Closures are reported over the trailing hour and an alarm needs open priority-ten work.
#[test]
fn close_watch_checks_rate_age_and_ready_work() {
    let mut items = vec![
        json!({"key":"plangraph:A", "state":"done", "done_at":"1970-01-01T00:16:40Z"}),
        json!({"key":"plangraph:B", "state":"open", "priority":10}),
    ];
    let (signals, data) = closures(&items, "plangraph", 1060, 60, 900);
    assert!(signals.is_empty());
    assert_eq!(data["closed_last_hour"], 1);
    for state in ["open", "claimed", "in_review"] {
        items[1]["state"] = json!(state);
        let (signals, _) = closures(&items, "plangraph", 1061, 60, 900);
        assert_eq!(
            signals[0].evidence["open_items"],
            json!(["plangraph:B"]),
            "{state}"
        );
    }
    items.pop();
    assert!(closures(&items, "plangraph", 1061, 60, 900).0.is_empty());
}

/// Writers can publish a shorter or longer review budget than the oversight default.
#[test]
fn writer_review_holds_use_the_published_deadline() {
    let run = json!({"run_id":"writer", "role":"implement", "status":"waiting",
        "review_wait_started":1000, "review_deadline_unix":2800});
    assert!(review_holds(std::slice::from_ref(&run), 2800, 3600).is_empty());
    assert_eq!(
        review_holds(&[run], 2801, 3600)[0].evidence["deadline"],
        2800
    );
}

/// Waiting writer records from the native supervisor already carry a start timestamp.
#[test]
fn waiting_writer_uses_its_start_and_running_writer_does_not_alert() {
    let mut run = json!({"run_id":"writer", "role":"implement", "run_kind":"native-codex",
        "status":"waiting", "started":1000});
    assert!(review_holds(std::slice::from_ref(&run), 1100, 100).is_empty());
    assert_eq!(
        review_holds(std::slice::from_ref(&run), 1101, 100)[0].subject,
        "writer"
    );
    run["status"] = json!("running");
    assert!(review_holds(&[run], 1101, 100).is_empty());
}
