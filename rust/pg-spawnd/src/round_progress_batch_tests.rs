use super::*;
use pg_worker_core::run::record::Status;

const PR: &str = "https://forge/p/1";

fn card(item: &str, fields: Value) -> Args {
    let mut fields = fields.as_object().unwrap().clone();
    fields.insert("item_key".into(), json!(item));
    fields.insert("batch_key".into(), json!("p:BATCH"));
    json!({"card": fields}).as_object().unwrap().clone()
}

fn save_run(state: &Path, id: &str, item: &str, fields: &Value, status: Status) {
    let mut record = fields.clone();
    record["role"] = json!("implement");
    record["item_key"] = json!(item);
    crate::runs::create(state, id, "fixture", record, status)
        .ok()
        .unwrap();
}

#[test]
fn an_initial_batch_holds_all_members_and_does_not_consume_fix_round_one() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let initial = admit(state, &card("p:A", json!({}))).ok().unwrap();
    assert_eq!(initial.fields["round_cause"], "initial");
    assert!(initial.fields["writer_round"].is_null());
    save_run(
        state,
        "run-initial",
        "p:A",
        &initial.fields,
        Status::Running,
    );
    drop(initial);
    let fix = card("p:B", json!({"round_cause":"red_ci","failing_checks":5}));
    assert!(admit(state, &fix)
        .err()
        .unwrap()
        .into_error_data()
        .message
        .starts_with("round_in_flight"));
    let path = state.join("runs/run-initial/record.json");
    let mut record = read_json(&path).ok().unwrap();
    record["status"] = json!("completed");
    std::fs::write(path, record.to_string()).unwrap();
    let first_fix = admit(state, &fix).ok().unwrap();
    assert_eq!(first_fix.fields["writer_round"], 1);
    assert_eq!(first_fix.fields["round_cause"], "red_ci");
    assert_eq!(first_fix.fields["batch_key"], "p:BATCH");
}

#[test]
fn production_typed_batch_input_needs_no_explicit_initial_cause() {
    let dir = tempfile::tempdir().unwrap();
    let prompt = include_str!("../tests/fixtures/feeder-batch-input.txt");
    let seed = pg_spawnd::batch_writer_brief::typed_keys(prompt)
        .unwrap()
        .unwrap();
    let args = json!({"prompt":prompt,"card":{"item_key":seed[0]}});
    let run = admit(dir.path(), args.as_object().unwrap()).ok().unwrap();
    assert_eq!(run.fields["batch_key"], seed[0]);
    assert_eq!(run.fields["round_cause"], "initial");
    assert!(run.fields["writer_round"].is_null());
}

#[test]
fn the_fourth_repair_is_refused_and_a_delivered_replan_gives_the_ledger_no_new_allowance() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let mut args = card(
        "p:A",
        json!({"pr":PR,"round_cause":"fast_check","failing_checks":5}),
    );
    for i in 1..=3 {
        let admitted = admit(state, &args).ok().unwrap();
        assert_eq!(admitted.fields["writer_round"], i);
        save_run(
            state,
            &format!("run-fix{i}"),
            "p:A",
            &admitted.fields,
            Status::Completed,
        );
    }
    let stopped = admit(state, &args)
        .err()
        .expect("the fourth repair round must stop");
    assert!(stopped.into_error_data().message.starts_with("round_cap"));
    args["card"]["failing_checks"] = json!(2);
    args["card"]["item_key"] = json!("p:B");
    let stopped = admit(state, &args)
        .err()
        .expect("a lower count does not reopen the ledger");
    assert!(stopped.into_error_data().message.starts_with("round_cap"));
    // Even with a delivered replan of the capped PR the ledger keeps its count: no fresh allowance.
    crate::round_replan::enqueue(state, "p:BATCH", "p:A", PR, "round_cap")
        .ok()
        .unwrap();
    let job = std::fs::read_dir(state.join("replans"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .unwrap();
    let mut saved = read_json(&job).ok().unwrap();
    saved["plan"] = json!({"slices":[]});
    saved["report"] = json!("sent");
    std::fs::write(job, saved.to_string()).unwrap();
    assert!(admit(state, &args)
        .err()
        .expect("a delivered replan does not reopen the ledger")
        .into_error_data()
        .message
        .starts_with("round_cap"));
}

#[test]
fn a_review_snapshot_is_validated_against_the_member_that_earned_it() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let source = state.join("verdict.json");
    std::fs::write(
        &source,
        json!({"writer_run_id":"run-reviewfix","item_key":"p:A",
        "pr":null,"verdict":"REQUEST_CHANGES","findings":[]})
        .to_string(),
    )
    .unwrap();
    let a = card(
        "p:A",
        json!({"round_cause":"review_finding","round_verdict_file":source}),
    );
    let admitted = admit(state, &a).ok().unwrap();
    save_run(
        state,
        "run-reviewfix",
        "p:A",
        &admitted.fields,
        Status::Completed,
    );
    drop(admitted);
    let b = card(
        "p:B",
        json!({"pr":PR,"round_cause":"rebase_main","failing_checks":1}),
    );
    assert_eq!(admit(state, &b).ok().unwrap().fields["writer_round"], 2);
}

#[test]
fn a_fix_admitted_native_run_is_judged_by_its_saved_turns_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let args = card("p:A", json!({"round_cause":"red_ci","failing_checks":2}));
    let admitted = admit(state, &args).ok().unwrap();
    assert_eq!(admitted.fields["writer_round"], 1);
    let mut fields = admitted.fields.clone();
    fields["run_kind"] = json!("native-codex");
    fields["native_fix_rounds"] = json!([
        {"writer_round":2,"round_cause":"review_finding","round_blockers":3,"round_failing_checks":0},
        {"writer_round":3,"round_cause":"review_finding","round_blockers":1,"round_failing_checks":0}
    ]);
    save_run(state, "run-nativefix", "p:A", &fields, Status::Completed);
    drop(admitted);
    let rounds = round_history(state, "p:BATCH").ok().unwrap();
    assert_eq!(
        rounds
            .iter()
            .map(|r| r["writer_round"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(rounds[0]["round_blockers"], 3);
    assert_eq!(rounds[1]["round_blockers"], 1);
    let next = admit(state, &card("p:A", json!({}))).ok().unwrap();
    assert_eq!(next.fields["writer_round"], 3);
}

#[test]
fn a_fix_admitted_native_run_without_saved_turns_still_needs_its_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let args = card("p:A", json!({"round_cause":"review_finding"}));
    let admitted = admit(state, &args).ok().unwrap();
    let mut fields = admitted.fields.clone();
    fields["run_kind"] = json!("native-codex");
    save_run(state, "run-nativebare", "p:A", &fields, Status::Completed);
    drop(admitted);
    let refused = admit(state, &card("p:A", json!({}))).err().unwrap();
    assert!(refused
        .into_error_data()
        .message
        .starts_with("round_verdict_missing"));
}
