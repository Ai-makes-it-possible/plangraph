use super::*;

#[test]
fn chain_pages_are_bounded_and_attach_each_run_once() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    for n in 0..40 {
        let run = format!("run-page{n}");
        let path = state.join("runs").join(&run).join("record.json");
        let record = json!({"run_id":run,"status":"running"});
        publish(state, &path, &record).unwrap();
        super::super::chain_record::write(
            state,
            &serde_json::from_value::<
                super::super::chain_record::Receipt<super::super::chain_record::Vote>,
            >(json!({"schema":1,"batch_id":"fixture","writer_run_id":run,
            "repository":"demo/repo","items":[{"key":"demo:ONE","revision":"r1"}],
            "attempt":1,"time":chrono::Utc::now(),"state":"accepted",
            "head":"fixture","basis":"x".repeat(30_000),"seats":[],"waiting":[]}))
            .unwrap(),
        )
        .unwrap();
    }
    let mut cursor = 0;
    let mut votes = std::collections::BTreeSet::new();
    loop {
        let page = page(state, cursor).unwrap();
        assert!(serde_json::to_vec(&page).unwrap().len() < 1024 * 1024);
        let mut runs = std::collections::BTreeSet::new();
        for row in page["rows"].as_array().unwrap() {
            if row["chain"]["vote.json"].is_object() {
                assert!(runs.insert(row["run_id"].as_str().unwrap()));
            }
        }
        votes.extend(runs.into_iter().map(str::to_owned));
        let next = page["next_cursor"].as_u64().unwrap();
        assert!(next > cursor);
        cursor = next;
        if page["more"] == false {
            break;
        }
    }
    assert_eq!((cursor, votes.len()), (80, 40));
}

/// Chain receipts wake journal consumers even when the run projection is unchanged.
#[test]
fn chain_update_advances_the_lifecycle_cursor() {
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("runs/run-chain/record.json");
    let record = json!({"run_id":"run-chain", "run_kind":"native-codex", "status":"running"});
    publish(state.path(), &path, &record).unwrap();
    publish(state.path(), &path, &record).unwrap();
    assert_eq!(page(state.path(), 0).unwrap()["next_cursor"], 1);
    chain_changed(state.path(), "run-chain").unwrap();
    let update = page(state.path(), 1).unwrap();
    assert_eq!(update["next_cursor"], 2);
    assert_eq!(update["rows"][0]["run_id"], "run-chain");
}

#[test]
fn chain_update_uses_the_record_recovered_under_the_journal_lock() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let relative = PathBuf::from("runs/run-chain/record.json");
    let path = state.join(&relative);
    let record = json!({"run_id":"run-chain", "run_kind":"native-codex", "status":"running"});
    publish(state, &path, &record).unwrap();
    let mut current = record.clone();
    current["local_detail"] = json!("written by another publisher");
    assert_eq!(projection(&record), projection(&current));
    let entry = Entry {
        path: relative,
        record: current.clone(),
    };
    durable_write(
        &state.join("run-lifecycle/2.json"),
        &serde_json::to_vec(&entry).unwrap(),
    )
    .unwrap();

    chain_changed(state, "run-chain").unwrap();

    assert_eq!(page(state, 2).unwrap()["next_cursor"], 3);
    assert_eq!(
        super::super::record_file::read_json(&path).unwrap(),
        current
    );
}

/// Admission timeout owns the final outcome after a successful stop in either publisher.
#[test]
fn admission_timeout_survives_a_late_runner_write() {
    for journal in [false, true] {
        let state = tempfile::tempdir().unwrap();
        let path = state.path().join("runs/run-admission/record.json");
        let publish = |record: &Value| {
            if journal {
                super::publish(state.path(), &path, record).unwrap();
            } else {
                publish_cancellation_projection(&path, record).unwrap();
            }
        };
        let stored = || serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();
        let cancelled =
            json!({"run_id":"run-admission", "status":"cancelled", "exit_code":1, "ended":2});
        let mut timeout = cancelled.clone();
        timeout["status"] = json!("failed");
        timeout["reason"] = json!("base_admission_timeout");
        timeout["error"] = json!("base_admission_timeout");
        timeout["ended"] = json!(3);
        publish(&cancelled);
        let mut foreign = timeout.clone();
        foreign["run_id"] = json!("run-foreign");
        publish(&foreign);
        assert_eq!(stored(), cancelled);
        publish(&timeout);
        assert_eq!(stored(), timeout);
        publish(&json!({"run_id":"run-admission", "status":"failed", "exit_code":137, "ended":4}));
        assert_eq!(stored(), timeout);
    }
}

/// A saved native writer session and a bound batch can still reopen after cancellation.
#[test]
fn cancelled_native_activation_can_reopen() {
    for binding in ["session_id", "batch_steps_file"] {
        let state = tempfile::tempdir().unwrap();
        let path = state.path().join("runs/run-resume/record.json");
        let mut active = json!({"run_id":"run-resume", "run_kind":"native-codex",
            "status":"running", "started":1});
        active[binding] = json!("fixture");
        let mut cancelled = active.clone();
        cancelled["status"] = json!("cancelled");
        cancelled["ended"] = json!(2);
        cancelled["exit_code"] = json!(1);
        publish(state.path(), &path, &cancelled).unwrap();
        publish(state.path(), &path, &active).unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved, active);
    }
}
