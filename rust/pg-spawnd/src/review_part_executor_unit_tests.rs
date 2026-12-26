use super::*;
use pg_worker_core::run::record::Status;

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

const DENIED: &str = r#"{"type":"error","error":{"message":"Invalid API key","status":401}}"#;
const WRITER: &str = "run-00000000000000000000000000000001";

/// A finished seat that the stop scan has not read yet, ended with `stdout`.
fn finished(state: &Path, id: &str, stdout: &str) -> Attempt {
    let passed = stdout.contains("VERDICT: PASS");
    let leg = json!({"id":"fixture","model":"m"});
    let mut record = json!({"run_id":id, "ended":1, "exit_code":i32::from(!passed),
        "status":if passed { "completed" } else { "failed" }, "stdout_tail":stdout,
        "attempts":[{"leg":leg, "stdout_tail":stdout}]});
    if passed {
        record["verdict"] = json!("pass");
    }
    save_attempt(state, &record)
}

/// Read one batch of seats, one part each from `first`, and say whether the review stopped.
fn scan(state: &Path, saved: &mut state_file::Saved, first: usize, seats: &[&str]) -> bool {
    for (offset, stdout) in seats.iter().enumerate() {
        let part = first + offset;
        let id = format!("run-{:032}", 100 * (part + 1) + saved.attempts[part].len());
        saved.attempts[part].push(finished(state, &id, stdout));
    }
    let stopped = stop::Stopped::of(state, &Args::new(), "fixture");
    stop::settle(state, "fixture", saved, &stopped)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    stopped.reason().is_some()
}

fn unread(parts: usize) -> state_file::Saved {
    state_file::Saved {
        attempts: vec![vec![]; parts],
        answers: BTreeMap::new(),
    }
}

/// Only parts that follow each other count, and a passed part breaks the row.
#[test]
fn only_parts_in_a_row_stop_a_split_review() {
    let state = tempfile::tempdir().unwrap();
    let mut saved = unread(6);
    let pass = "VERDICT: PASS\n";
    assert!(!scan(state.path(), &mut saved, 0, &[DENIED, pass]));
    assert!(!scan(state.path(), &mut saved, 2, &[DENIED, DENIED]));
    assert!(scan(state.path(), &mut saved, 4, &[DENIED]));
}

/// The stop is decided after each reply in order, so a later reply of the same poll cannot undo it.
#[test]
fn a_later_reply_of_the_same_poll_cannot_undo_a_stop() {
    let state = tempfile::tempdir().unwrap();
    let mut saved = unread(4);
    let replies = [DENIED, DENIED, DENIED, "VERDICT: PASS\n"];
    assert!(scan(state.path(), &mut saved, 0, &replies));
}

/// A part whose hedge passed holds no place in the row.
#[test]
fn a_part_with_a_verdict_does_not_count_its_failed_seat() {
    let state = tempfile::tempdir().unwrap();
    let mut saved = unread(3);
    saved.attempts[1].push(finished(
        state.path(),
        "run-00000000000000000000000000000009",
        "VERDICT: PASS\n",
    ));
    assert!(!scan(
        state.path(),
        &mut saved,
        0,
        &[DENIED, DENIED, DENIED]
    ));
}

/// A seat that ends after the stop scan stays active until the next scan reads it.
#[test]
fn an_attempt_ends_only_once_the_stop_scan_read_it() {
    let state = tempfile::tempdir().unwrap();
    let mut attempts = [finished(
        state.path(),
        "run-00000000000000000000000000000008",
        "VERDICT: PASS\n",
    )];
    let (verdict, active, latest) = inspect_read(state.path(), &attempts);
    assert!(verdict.is_none() && active.is_some() && latest.is_some());
    attempts[0].settled = true;
    let (verdict, active, _) = inspect_read(state.path(), &attempts);
    assert!(verdict.is_some() && active.is_none());
}

fn refuse(state: &Path, id: &str, leg: &str) {
    let extra = json!({"stderr_tail":"HTTP 410: gone"});
    let mut record = crate::runs::create(state, id, "local", extra, Status::Failed)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let leg = json!({"id":leg,"model":leg});
    assert!(stop::refuse_gone(state, Some(WRITER), &mut record, &leg));
}

/// An early end names the refusal its own seats received or one of their route, no other leg's.
#[test]
fn a_leg_outside_the_route_explains_no_stuck_part() {
    let state = tempfile::tempdir().unwrap();
    let elsewhere = "run-00000000000000000000000000000002";
    refuse(state.path(), elsewhere, "elsewhere");
    let route = json!({"legs":[{"id":"mine"}]});
    let stuck = ["run-00000000000000000000000000000009"];
    let refused = stop::Refused::load(state.path(), WRITER);
    assert!(refused.explaining(&stuck, &route).is_none());
    let own = refused.explaining(&[elsewhere], &route).expect("received");
    assert!(own.describe().contains("elsewhere"), "{}", own.describe());

    refuse(state.path(), "run-00000000000000000000000000000003", "mine");
    let refused = stop::Refused::load(state.path(), WRITER);
    let routed = refused.explaining(&stuck, &route).expect("routed");
    assert!(routed.describe().contains("mine"), "{}", routed.describe());
}

/// The weak leg that replaces a refused smart leg reviews as one of two seats.
#[test]
fn a_weak_leg_that_moves_up_loses_the_single_seat_tag() {
    let args = json!({"card":{"native_writer_run":WRITER}});
    for (candidates, tag) in [
        (json!(["smart"]), "smart_review_weak_pair"),
        (json!(["smart", "next"]), "smart_review_seat"),
    ] {
        let state = tempfile::tempdir().unwrap();
        refuse(
            state.path(),
            "run-00000000000000000000000000000002",
            "smart",
        );
        let smart = json!({"id":"smart","harness":"claude","model":"a","family":"a"});
        let next = json!({"id":"next","harness":"claude","model":"b","family":"b"});
        let mut plan = json!({"first_leg":smart, "legs":[smart, next],
            "reasons":["smart_review_seat"], "smart_review_candidates":candidates});
        stop::skip_refused(state.path(), args.as_object().unwrap(), &mut plan);
        assert_eq!(plan["first_leg"], next, "{plan}");
        assert_eq!(plan["reasons"], json!([tag]), "{plan}");
    }
}

/// A refusal that cannot be stored fails the attempt: it stays unread and no part moves on.
#[test]
fn a_refusal_that_cannot_be_stored_is_an_error_of_the_attempt() {
    let state = tempfile::tempdir().unwrap();
    std::fs::write(
        state.path().join("review-refused"),
        "a file, not a directory",
    )
    .unwrap();
    let mut saved = unread(1);
    let gone = r#"{"type":"error","error":{"message":"gone","status":410}}"#;
    saved.attempts[0].push(finished(
        state.path(),
        "run-00000000000000000000000000000007",
        gone,
    ));
    let stopped = stop::Stopped::of(state.path(), &Args::new(), "fixture");
    let error =
        stop::settle(state.path(), "fixture", &mut saved, &stopped).expect_err("the write fails");
    let message = error.into_error_data().message.into_owned();
    assert!(
        message.ends_with("could not store its refusal"),
        "{message}"
    );
    assert!(!saved.attempts[0][0].settled && !saved.attempts[0][0].gone);
}
