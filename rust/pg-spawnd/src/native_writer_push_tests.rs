use super::*;

/// Terminal process status and the stage reached by the candidate are independent facts.
#[test]
fn native_writer_reports_the_stage_with_evidence() {
    for (mut driver, stage) in [
        (
            Fake {
                stale: true,
                ..fake()
            },
            None,
        ),
        (
            Fake {
                lease_spent_at: "turn",
                ..fake()
            },
            Some("admitted"),
        ),
        (
            Fake {
                uncommitted_turns: 10,
                ..fake()
            },
            Some("writing"),
        ),
        (
            Fake {
                gates: false,
                ..fake()
            },
            Some("committed"),
        ),
        (
            Fake {
                defer_review_on: Some(1),
                ..fake()
            },
            Some("gates_passed"),
        ),
        (
            Fake {
                push_error: Some("cargo push preflight: cache lease held"),
                push_failures: 1,
                ..fake()
            },
            Some("reviewed"),
        ),
        (
            Fake {
                no_push_target: true,
                ..fake()
            },
            Some("reviewed"),
        ),
        (fake(), Some("pushed")),
    ] {
        let record = run(&mut driver, json!({"item_key":"demo:ITEM"}), "brief");
        assert_eq!(
            record["pipeline_progress"]["stage"].as_str(),
            stage,
            "{record}"
        );
        if stage.is_some() {
            assert_eq!(record["pipeline_progress"]["head"], record["final_head"]);
        }
    }
}

/// Acceptance releases the writer slot and keeps the exact session and checkout for a fix.
#[test]
fn accepted_batch_releases_capacity_and_preserves_its_resume_identity() {
    let checkout = tempfile::tempdir().unwrap();
    let mut driver = fake();
    let record = run(&mut driver, json!({"cwd": checkout.path()}), "brief");

    assert_eq!(record["status"], "completed");
    assert!(record["ended"].is_number());
    assert!(pg_worker_core::run_finished(&record).unwrap());
    assert_eq!(driver.calls, [None]);
    let acceptance = &record["reviews"][0]["head_acceptance"];
    assert_eq!(acceptance["head"], record["final_head"]);
    assert_eq!(acceptance["writer"]["session_id"], "same-session");
    assert_eq!(acceptance["writer"]["cwd"], json!(checkout.path()));

    let session = acceptance["writer"]["session_id"].as_str().unwrap();
    let resumed = run_resume(&mut driver, record.clone(), session, "fix a landing issue");
    assert_eq!(driver.calls, [None, Some("same-session".into())]);
    assert_eq!(resumed["cwd"], record["cwd"]);
    assert_eq!(resumed["final_head"], "final-head-2");
    assert_eq!(resumed["reviews"][0]["head_acceptance"], *acceptance);
}

/// A host cache refusal leaves the accepted head eligible for push-only resume.
#[test]
fn accepted_head_retries_host_cargo_preflight_without_a_writer_or_review() {
    let mut driver = Fake {
        push_failures: 1,
        push_error: Some("cargo push preflight: cache lease held"),
        ..fake()
    };
    let blocked = run(&mut driver, json!({}), "brief");
    assert_eq!(blocked["push_pending"], "final-head", "{blocked}");
    assert_eq!(driver.calls, [None]);
    assert_eq!(driver.reviews.len(), 1);

    let mut stale = blocked.clone();
    stale["push_pending"] = json!("other-head");
    let refused = run_resume(&mut driver, stale, "same-session", "retry");
    assert_eq!(refused["status"], "failed", "{refused}");
    assert_eq!(driver.pushed, ["final-head"]);
    assert_eq!(driver.calls, [None]);

    let done = run_resume(&mut driver, blocked, "same-session", "retry");
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["pushed"], "refs/heads/lane/fixture");
    assert!(done["push_pending"].is_null());
    assert_eq!(driver.pushed, ["final-head", "final-head"]);
    assert_eq!(driver.calls, [None]);
    assert_eq!(driver.reviews.len(), 1);
}

/// A push queued by a record written before the review order has no times on its ACCEPT and its
/// green run: the same head is reviewed again, then tested, then pushed.
#[test]
fn a_push_queued_before_the_review_order_reviews_the_same_head_again() {
    let mut driver = Fake {
        push_failures: 1,
        push_error: Some("cargo push preflight: cache lease held"),
        ..fake()
    };
    let mut old = run(&mut driver, json!({}), "brief");
    assert_eq!(old["push_pending"], "final-head", "{old}");
    assert_eq!(driver.reviews.len(), 1);
    for (row, field) in [("review", "accepted_at"), ("fast_checks", "started_at")] {
        old[row].as_object_mut().unwrap().remove(field);
    }
    for seat in old["review"]["seats"].as_array_mut().into_iter().flatten() {
        seat.as_object_mut().unwrap().remove("accepted_at");
    }
    let done = run_resume(&mut driver, old, "same-session", "retry");
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(driver.reviews.len(), 2, "the same head is reviewed again");
    assert_eq!(driver.pushed, ["final-head", "final-head"]);
    assert!(done["push_pending"].is_null());
}

/// Reopening an accepted request preserves it through a missing stamp and another cap refusal.
#[test]
fn saved_push_retry_requires_the_stamp_and_preserves_the_accepted_head() {
    let mut driver = Fake {
        push_failures: 2,
        push_error: Some("protected push refused:\n  cargo_target_cap: fixture cache is full"),
        ..fake()
    };
    let blocked = run(&mut driver, json!({}), "brief");
    assert_eq!(blocked["push_pending"], "final-head", "{blocked}");
    let review = blocked["review"].clone();

    let stamps = std::mem::take(&mut driver.stamped);
    let unstamped = run(&mut driver, blocked, "retry");
    assert_eq!(unstamped["status"], "failed", "{unstamped}");
    assert_eq!(unstamped["push_pending"], "final-head");
    assert!(unstamped["reason"]
        .as_str()
        .unwrap()
        .contains("green stamp"));
    assert_eq!(driver.pushed, ["final-head"]);

    driver.stamped = stamps;
    let still_blocked = run(&mut driver, unstamped, "retry");
    assert_eq!(
        still_blocked["push_pending"], "final-head",
        "{still_blocked}"
    );
    assert_eq!(still_blocked["review"], review);
    assert_eq!(still_blocked["push_failures"].as_array().unwrap().len(), 2);
    assert!(still_blocked["reason"]
        .as_str()
        .unwrap()
        .contains("cargo_target_cap"));

    let done = run(&mut driver, still_blocked, "retry");
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["pushed"], "refs/heads/lane/fixture");
    assert_eq!(done["review"], review);
    assert!(done["push_pending"].is_null());
    assert_eq!(driver.pushed, ["final-head"; 3]);
    assert_eq!(driver.calls, [None]);
    assert_eq!(driver.reviews.len(), 1);
}

#[test]
fn push_gate_fix_turn_without_new_commit_keeps_the_refusal() {
    let mut driver = Fake {
        push_failures: 1,
        head_script: vec!["base", "final-head"],
        ..fake()
    };

    let record = run(&mut driver, json!({}), "brief");

    assert_eq!(record["status"], "failed", "{record}");
    assert_eq!(driver.pushed, ["final-head"]);
    assert_eq!(driver.reviews.len(), 1);
    assert_eq!(record["resumes"], 1);
    let reason = record["reason"].as_str().unwrap();
    assert!(reason.contains("no_commit"));
    assert!(reason.contains("pre-push: fixture scrub hit"));
}

#[test]
fn push_gate_fix_turn_reviews_and_pushes_the_new_commit() {
    let mut driver = Fake {
        push_failures: 1,
        ..fake()
    };

    let record = run(&mut driver, json!({}), "brief");

    assert_eq!(record["status"], "completed", "{record}");
    assert_eq!(driver.calls, [None, Some("same-session".into())]);
    assert!(driver.prompts[1].contains("pre-push: fixture scrub hit"));
    assert_eq!(driver.pushed, ["final-head", "final-head-2"]);
    assert_eq!(driver.stamped, driver.pushed);
    assert_eq!(record["review"]["head"], "final-head-2");
    assert_eq!(record["pushed"], "refs/heads/lane/fixture");
    assert_eq!(
        record["push_failures"][0]["output"],
        "pre-push: fixture scrub hit"
    );
}

#[test]
fn push_gate_fix_turn_stops_with_gate_output_when_the_budget_is_exhausted() {
    let mut driver = Fake {
        push_failures: 99,
        ..fake()
    };

    let record = run(&mut driver, json!({}), "brief");

    assert_eq!(driver.pushed.len(), 3);
    assert_eq!(record["status"], "failed");
    assert_eq!(record["exit_code"], 7);
    assert!(record["reason"]
        .as_str()
        .unwrap()
        .contains("pre-push: fixture scrub hit"));
    assert_eq!(record["push_failures"].as_array().unwrap().len(), 3);
    assert_eq!(record["final_head"], "final-head-3");
    assert!(record["pushed"].is_null());
}

/// An explicit reopen retains incident history and gives the new attempt a fresh budget.
#[test]
fn reopening_preserves_push_refusals_and_resets_the_retry_budget() {
    let mut record = json!({});
    for _ in 0..3 {
        push_failure(&mut record, "old", "refused");
    }
    clear_ended(&mut record, RESUME_REOPEN_FIELDS);
    assert_eq!(record["push_failures"].as_array().unwrap().len(), 3);
    assert_eq!(push_failure(&mut record, "new", "refused again"), 1);
    assert_eq!(record["push_failures"].as_array().unwrap().len(), 4);
}
