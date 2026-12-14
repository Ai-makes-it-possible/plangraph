//! Exercise mixed native fix failures through the writer lifecycle and shared history.
use super::*;

const PR: &str = "https://forge/p/1";

fn save_record(state: &std::path::Path, record: &Value) {
    let dir =
        pg_worker_core::run::record::run_dir(state, record["run_id"].as_str().unwrap()).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("record.json"), record.to_string()).unwrap();
}

fn initial(state: &std::path::Path, id: &str) -> Value {
    let mut record = json!({
        "run_id": id, "run_kind": "native-codex", "role": "implement",
        "status": "running", "item_key": "p:I", "host": "fixture"
    });
    let args = json!({"role":"implement","card":{
        "item_key":"p:I","batch_key":"p:B","pr":PR
    }});
    let admitted = crate::round_progress::admit(state, args.as_object().unwrap())
        .ok()
        .unwrap();
    record
        .as_object_mut()
        .unwrap()
        .extend(admitted.fields.as_object().unwrap().clone());
    record["round_pr"] = json!(PR);
    save_record(state, &record);
    record
}

/// Two affected-check repairs and a review finding share the same progress window.
#[test]
fn mixed_native_failures_consume_the_same_round_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let mut driver = Fake {
        fast_failures: 2,
        verdicts: vec![("ACCEPT", 0), ("ACCEPT", 0), ("REQUEST_CHANGES", 1)],
        round_state: Some(dir.path().into()),
        ..fake()
    };
    let record = run(&mut driver, initial(dir.path(), "run-mixed"), "fixture");
    save_record(dir.path(), &record);
    let rounds = crate::round_progress::round_history(dir.path(), "p:B")
        .ok()
        .unwrap();
    assert_eq!(
        rounds
            .iter()
            .map(|round| round["round_cause"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["fast_check", "fast_check", "review_finding"],
    );
    assert_eq!(rounds[2]["writer_round"], 3);
    assert_eq!(record["round_stop"], "no_progress");
    assert_eq!(driver.calls.len(), 3);
    assert_eq!(
        crate::round_replan::stall_status(dir.path(), "p:B", PR, 1).ok(),
        Some(Some(false)),
    );
}

/// The next writer sees the native session's eight numbered failures.
#[test]
fn an_external_writer_cannot_bypass_the_native_round_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    let mut driver = Fake {
        verdicts: [20, 15, 9, 8, 7, 6, 5, 4]
            .map(|count| ("REQUEST_CHANGES", count))
            .to_vec(),
        round_state: Some(dir.path().into()),
        ..fake()
    };
    let record = run(&mut driver, initial(dir.path(), "run-eight"), "fixture");
    save_record(dir.path(), &record);
    assert_eq!(record["round_stop"], "round_cap");
    assert_eq!(driver.calls.len(), 8);
    let args = json!({"card":{"item_key":"p:I","batch_key":"p:B","pr":PR,
        "round_cause":"fast_check","failing_checks":1}});
    let refusal = crate::round_progress::admit(dir.path(), args.as_object().unwrap())
        .err()
        .expect("ninth round refused");
    assert!(refusal.into_error_data().message.starts_with("round_cap:"));
}
