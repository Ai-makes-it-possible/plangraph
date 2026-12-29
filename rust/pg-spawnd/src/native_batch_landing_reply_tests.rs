//! Verify recovery after the landing receipt reaches disk before its reply.
use super::fixture_tests::setup;
use pg_spawnd::step_runner::StepActions;
use std::fs;

#[test]
/// Resume a saved handover after the caller lost the reply during notification.
fn native_batch_handover_recovers_a_lost_reply_exactly_once() {
    let (root, mut actions, head) = setup();
    actions.claim(&["demo:ONE".into()]).unwrap();
    let ci = actions.ci_class(&head, 7).unwrap();
    let evidence = ci.evidence;
    let state = root.path();
    pg_worker_core::run::lifecycle::publish(
        state,
        &state.join("runs/run-fixture/record.json"),
        &actions.record,
    )
    .unwrap();
    let journal = state.join("run-lifecycle");
    let backup = state.join("fixture-journal");
    fs::rename(&journal, &backup).unwrap();
    fs::write(&journal, b"unavailable").unwrap();
    assert!(actions.handover(&head, 7, &evidence).is_err());
    let landing = state.join("runs/run-fixture/chain/landing.json");
    let saved = fs::read(&landing).expect("handover took effect before the reply failed");
    let row: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(row["repository"], "demo/repo");
    assert_eq!(row["batch_id"], "run-fixture");
    assert_eq!(row["writer_run_id"], "run-fixture");
    assert_eq!(row["reviewed_head"], head);
    assert_eq!(row["number"], 7);
    assert_eq!(row["ci"], serde_json::json!({"run":19,"attempt":2}));
    let pending = landing.with_extension("json.notify-pending");
    assert!(pending.is_file());
    fs::remove_file(&journal).unwrap();
    fs::rename(&backup, &journal).unwrap();

    let tools = state.join("tools");
    fs::remove_file(tools.join("gh.called")).unwrap();
    actions.claim = None;
    let cursor = || {
        pg_worker_core::run::lifecycle::page(state, 0).unwrap()["next_cursor"]
            .as_u64()
            .unwrap()
    };
    let before = cursor();
    assert_eq!(actions.handover(&head, 7, &evidence).unwrap().pr, 7);
    assert!(!pending.exists());
    assert_eq!(cursor(), before + 1);
    assert_eq!(actions.handover(&head, 7, &evidence).unwrap().pr, 7);
    assert_eq!(cursor(), before + 1);
    assert_eq!(fs::read(landing).unwrap(), saved);
    assert!(!tools.join("gh.called").exists());
    assert!(!tools.join("fixture-pr-created").exists());
}
