use super::*;

/// Publish the receipt and record a first registration leaves for retry.
fn implicit_launch_receipt(state: &Path, card: &Value, prompt: &str) -> Value {
    let launch = LaunchKey::from_request(card, prompt).unwrap();
    let run = "run-first";
    let (batch, implicit) = launch.bindings(run);
    let receipt: Receipt<Admission> = serde_json::from_value(json!({
        "schema": chain_record::SCHEMA, "batch_id": batch, "writer_run_id": run,
        "repository": card["batch_steps"]["repo"], "time": chrono::Utc::now(),
        "attempt": 1, "state": "admitted", "items": [{"key":"demo:ONE","revision":"r1"}],
        "claimant": "fixture-holder", "computer": "fixture-worker",
        "branch": card["push_ref"], "base_commit": card["batch_steps"]["base"],
        "epochs": {"demo:ONE":7}, "implicit_launch": implicit,
    }))
    .unwrap();
    chain_record::write(state, &receipt).unwrap();
    let record = json!({"run_id": run, "status": "running", "run_kind": "native-codex"});
    let directory = pg_worker_core::run::record::run_dir(state, run).unwrap();
    std::fs::write(directory.join("record.json"), record.to_string()).unwrap();
    record
}

/// Build a card whose launcher supplies the batch ID.
fn implicit_card() -> Value {
    json!({"push_ref":"refs/heads/lane/fixture",
        "batch_steps":{"repo":"fixture/repo","base":"1".repeat(40)}})
}

/// A new registration run ID can replay the same request.
#[test]
fn retry_without_batch_id_returns_the_registered_run() {
    let state = tempfile::tempdir().unwrap();
    let card = implicit_card();
    let prompt = "Fixture\n\nPlan item: demo:ONE";
    let record = implicit_launch_receipt(state.path(), &card, prompt);
    let request = json!({"card":card,"prompt":prompt,
        "launch":{"places":0,"record":{"run_id":"run-retry"}}});
    let mut response = Vec::new();
    crate::lane_admit::execute(
        &["--state".into(), state.path().to_str().unwrap().into()],
        request.to_string().as_bytes(),
        &mut response,
    )
    .unwrap();
    let response: Value = serde_json::from_slice(&response).unwrap();
    assert_eq!(response["registration"], json!([record, false]));
    assert!(!state.path().join("runs/run-retry").exists());
}

/// Changing the card or prompt cannot take over another registration for the same items.
#[test]
fn independent_start_with_same_items_cannot_replay_the_admission() {
    let state = tempfile::tempdir().unwrap();
    let card = implicit_card();
    let first = "First start\n\nPlan item: demo:ONE";
    implicit_launch_receipt(state.path(), &card, first);
    let second = "Second start\n\nPlan item: demo:ONE";
    assert!(saved_run(state.path(), &card, second).unwrap().is_none());
    let mut other_card = card.clone();
    other_card["push_ref"] = json!("refs/heads/lane/other");
    assert!(saved_run(state.path(), &other_card, first)
        .unwrap()
        .is_none());
}
