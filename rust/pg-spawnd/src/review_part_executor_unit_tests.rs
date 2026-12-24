use super::*;

#[test]
fn launch_failure_count_resets_on_start_and_skips_refusals() {
    let mut count = 0;
    for outcome in [
        Some(false),
        Some(false),
        None,
        Some(false),
        Some(true),
        Some(false),
    ] {
        count = next_launch_failures(count, outcome);
    }
    assert_eq!(count, 2);
    assert_eq!(
        next_launch_failures(count, Some(false)),
        LAUNCH_FAILURE_LIMIT
    );
}

/// A hedge cannot replace a guard rejection or an artifact-only FAIL with a pass.
#[test]
fn review_part_hedge_keeps_guard_and_artifact_failures() {
    for (stored, tail, archived) in [
        ("fail", Some("VERDICT: PASS\n"), None),
        ("halt", Some("VERDICT: PASS\n"), None),
        ("halt", None, Some("VERDICT: PASS\n")),
        ("fail", None, Some("VERDICT: FAIL\n")),
    ] {
        let state = tempfile::tempdir().unwrap();
        let mut negative = json!({"run_id":"run-negative","status":"completed","exit_code":0,
            "ended":1,"verdict":stored});
        if let Some(tail) = tail {
            negative["stdout_tail"] = json!(tail);
        }
        if let Some(answer) = archived {
            let log = state.path().join("runs/run-negative/live.log");
            std::fs::create_dir_all(log.parent().unwrap()).unwrap();
            let frame = json!({"type":"result","is_error":false,"result":answer});
            std::fs::write(&log, format!("{frame}\n")).unwrap();
            negative["live_log"] = json!(log);
        }
        assert_eq!(
            crate::review_split::seat_verdict(state.path(), &negative),
            Some(SeatVerdict::Fail)
        );
        let pass = json!({"run_id":"run-pass","status":"completed","exit_code":0,
            "ended":2,"verdict":"pass","stdout_tail":"VERDICT: PASS\n"});
        let attempts = [negative, pass].map(|record| save_attempt(state.path(), &record));
        let (verdict, record) = inspect(state.path(), &attempts).0.unwrap();
        assert_eq!(
            verdict,
            SeatVerdict::Fail,
            "{stored}, artifact {archived:?}"
        );
        assert_eq!(record["run_id"], "run-negative");
    }
}

/// S8. Infrastructure failures in an archived answer allow reseating.
#[test]
fn review_part_s8_attempt_ignores_archived_scope_failure() {
    let state = tempfile::tempdir().unwrap();
    let log = state.path().join("runs/run-infra/live.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let frame = json!({"type":"result","is_error":false,
        "result":"Could not run any tools.\nVERDICT: FAIL\n"});
    std::fs::write(&log, format!("{frame}\n")).unwrap();
    let record = json!({"run_id":"run-infra","status":"completed","exit_code":0,
        "ended":1,"verdict":"fail","stdout_tail":"VERDICT: FAIL\n","live_log":log,
        "review_group":{"manifest_digest":"fixture"}});
    let attempts = [save_attempt(state.path(), &record)];
    assert!(inspect(state.path(), &attempts).0.is_none());
}

/// Persist one attempt through the record path read by reconciliation.
fn save_attempt(state: &Path, record: &Value) -> Attempt {
    let id = record["run_id"].as_str().unwrap();
    let path = state.join("runs").join(id).join("record.json");
    pg_worker_core::run::record_io::atomic_write_private(
        &path,
        &serde_json::to_vec(record).unwrap(),
    )
    .unwrap();
    Attempt {
        id: id.into(),
        dispatched: record["ended"].as_u64().unwrap(),
        failure: None,
        parameter_refused: false,
        settled: false,
        gone: false,
    }
}

/// An explicit negative vote wins regardless of which attempt completed first.
#[test]
fn fix_bhxe_hedged_part_keeps_the_stricter_completed_verdict() {
    for negative in ["REQUEST_CHANGES", "FAIL"] {
        let failing = ("run-negative", negative);
        let passing = ("run-pass", "PASS");
        for order in [[failing, passing], [passing, failing]] {
            let state = tempfile::tempdir().unwrap();
            let attempts: Vec<_> = order
                .into_iter()
                .enumerate()
                .map(|(index, (id, verdict))| {
                    save_attempt(
                        state.path(),
                        &json!({
                            "run_id":id, "status":"completed", "exit_code":0,
                            "chosen_leg":{"id":"claude-sonnet-5-5-high"},
                            "ended":index + 1, "verdict":verdict,
                            "stdout_tail":format!("VERDICT: {verdict}\n"),
                        }),
                    )
                })
                .collect();
            assert_eq!(
                inspect(state.path(), &attempts).0.unwrap().1["run_id"],
                "run-negative",
                "{order:?}"
            );
        }
    }
}

#[test]
fn missing_verdict_reseats_only_its_part() {
    let now = 10_000;
    assert!(needs_attempt(1, 3, None, now));
    assert!(!needs_attempt(1, 3, Some(now - HEDGE_SECONDS + 1), now));
    assert!(needs_attempt(1, 3, Some(now - HEDGE_SECONDS), now));
    assert!(!needs_attempt(3, 3, None, now));
}
