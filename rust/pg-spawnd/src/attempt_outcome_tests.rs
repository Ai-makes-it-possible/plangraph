use super::*;

/// Project each synthetic record with the identifiers and timestamps shared by all producers.
fn project_fixture(mut record: Value) -> Value {
    record["run_id"] = json!("run-fixture");
    record["host"] = json!("fixture");
    record
        .as_object_mut()
        .unwrap()
        .entry("role")
        .or_insert(json!("implement"));
    record["started"] = json!(1);
    record["ended"] = json!(2);
    project(record).unwrap()
}

/// A cancelled run can end after process creation, before a leg result was saved.
#[test]
fn a_leg_in_flight_is_recorded_as_the_path() {
    let record = json!({
        "status":"cancelled", "exit_code":1, "attempts":[], "chosen_leg":null,
        "dispatch_started":true, "job_id":"job-fixture", "pid":42, "pid_start":12,
        "launching_leg":"in-flight", "plan":{"legs":[
            {"id":"other", "harness":"codex", "model":"other-model"},
            {"id":"in-flight", "harness":"claude", "model":"flight-model", "effort":"high"}
        ]}
    });
    let row = project_fixture(record.clone());
    assert_eq!(row["leg"], "in-flight");
    assert_eq!(row["harness"], "claude");
    assert_eq!(row["requested_model"], "flight-model");
    assert_eq!(row["served_model"], "unwitnessed");
    assert_eq!(row["effort"], "high");
    assert_eq!(row["route"]["chosen"], "in-flight");
    assert_eq!(row["exit_class"], "cancelled");

    let mut missing = record;
    missing["launching_leg"] = json!("missing-from-plan");
    let row = project_fixture(missing);
    assert_eq!(row["leg"], "unwitnessed");
    assert_eq!(row["harness"], "unwitnessed");
    assert!(row["requested_model"].is_null());
}

/// Seat admission runs before process creation, so its tentative leg carries no model evidence.
#[test]
fn unstarted_review_leg_is_not_attributed_to_a_model() {
    let record = json!({
        "role":"review", "status":"refused", "exit_code":2, "harness":"claude",
        "refusal":"SpawnRefused", "error":"seat admission failed: fixture",
        "attempts":[], "chosen_leg":null, "launching_leg":"tentative",
        "plan":{"legs":[{"id":"tentative", "harness":"claude", "model":"selected-model"}]}
    });
    let row = project_fixture(record.clone());
    assert_eq!(row["exit_class"], "contract_defect");
    assert_eq!(row["leg"], "unwitnessed");
    assert!(row["route"]["chosen"].is_null());
    assert!(row["requested_model"].is_null());

    let mut unstarted = record;
    unstarted["status"] = json!("failed");
    unstarted["job_id"] = json!("job-fixture");
    unstarted["pid"] = Value::Null;
    unstarted["dispatch_started"] = json!(true);
    let row = project_fixture(unstarted);
    assert_eq!(row["leg"], "unwitnessed");
    assert!(row["requested_model"].is_null());
}

/// An orphaned routed run has process evidence but its plan alone cannot identify its leg.
#[test]
fn routed_orphan_without_leg_evidence_stays_unwitnessed() {
    let row = project_fixture(json!({
        "status":"failed", "reason":"orphaned", "exit_code":1, "harness":"claude",
        "job_id":"job-fixture", "pid":42, "pid_start":12, "dispatch_started":true,
        "attempts":[], "chosen_leg":null, "plan":{"legs":[
            {"id":"first", "harness":"claude", "model":"first-model"},
            {"id":"second", "harness":"claude", "model":"second-model"}
        ]}
    }));
    assert_eq!(row["harness"], "claude");
    assert_eq!(row["leg"], "unwitnessed");
    assert!(row["route"]["chosen"].is_null());
    assert!(row["requested_model"].is_null());
    assert_eq!(row["exit_class"], "worker_crash");
}

/// Match the record shape of each producer and keep stronger leg and model evidence first.
#[test]
fn every_spawn_path_records_its_model_and_outcome() {
    let launched = json!({"id":"launched", "harness":"claude", "model":"launched-model"});
    let chosen = json!({"id":"chosen", "harness":"codex", "model":"chosen-model"});
    let in_flight = json!({"id":"in-flight", "harness":"claude", "model":"flight-model"});
    let cases = [
        (
            "hand run",
            json!({"run_kind":"external-harness", "harness":"claude",
            "model":"hand-model", "requested_model":null, "status":"completed", "exit_code":0}),
            ("claude", "claude", "hand-model", "ok"),
        ),
        (
            "spawner",
            json!({"status":"failed", "exit_code":1, "chosen_leg":chosen,
            "launching_leg":"in-flight", "plan":{"legs":[launched, chosen, in_flight]},
            "attempts":[{"status":"failed", "leg":launched, "skip_reason":"outage: fixture"},
                {"status":"failed", "leg":in_flight, "served_witness_reason":"leg refused before launch"}]}),
            ("launched", "claude", "launched-model", "outage"),
        ),
        (
            "spawnd",
            json!({"status":"completed", "exit_code":0,
            "chosen_leg":chosen, "launching_leg":"in-flight", "plan":{"legs":[chosen, in_flight]},
            "requested_model":"record-model"}),
            ("chosen", "codex", "chosen-model", "ok"),
        ),
        (
            "native writer",
            json!({"run_kind":"native-codex", "status":"completed", "exit_code":0,
            "requested_model":"native-model", "effort":"high"}),
            ("native-codex", "codex", "native-model", "ok"),
        ),
        (
            "fleet session",
            json!({"run_kind":"fleet-session", "harness":"claude", "role":"orchestrate",
            "requested_model":"fleet-model", "model":"older-model", "status":"completed", "exit_code":0}),
            ("claude", "claude", "fleet-model", "ok"),
        ),
    ];
    for (name, record, (leg, harness, model, outcome)) in cases {
        let row = project_fixture(record);
        assert_eq!(row["leg"], leg, "{name}");
        assert_eq!(row["harness"], harness, "{name}");
        assert_eq!(row["requested_model"], model, "{name}");
        assert_eq!(row["exit_class"], outcome, "{name}");
    }
}

/// Preserve Keeper's character boundary while keeping an attempt with an oversized identifier.
#[test]
fn overlong_requested_model_does_not_invalidate_the_attempt() {
    for unit in ["a", "é"] {
        let bounded = unit.repeat(512);
        let overlong = unit.repeat(513);
        let hand_run = |model: &str| {
            json!({"run_kind":"external-harness", "harness":"claude",
            "status":"completed", "exit_code":0, "model":model})
        };
        let good = project_fixture(hand_run(&bounded));
        assert_eq!(good["requested_model"], bounded);

        let row = project_fixture(hand_run(&overlong));
        assert!(row["requested_model"].is_null());
        assert_eq!(row["attempt_id"], "run-fixture");
        assert_eq!(row["exit_class"], "ok");

        let mut stronger = hand_run(&bounded);
        stronger["requested_model"] = json!(overlong);
        assert!(project_fixture(stronger)["requested_model"].is_null());
    }
}

/// Classify native exits from their saved status, code and reason, with the generic rules as fallback.
#[test]
fn native_exit_codes_name_their_outcome() {
    let cases = [
        ("stopped", 10, "stop requested", None, "cancelled"),
        ("completed", 0, "", None, "ok"),
        ("failed", 11, "", None, "usage_limit"),
        ("refused", 3, "cpu_load: fixture", None, "contract_defect"),
        ("failed", 3, "", None, "check_fail"),
        ("failed", 4, "", None, "outage"),
        ("failed", 7, "blocked_no_diff", None, "needs_input"),
        ("failed", 7, "fast_checks_busy: fixture", None, "outage"),
        (
            "failed",
            7,
            "fast checks failed on fixture",
            None,
            "check_fail",
        ),
        ("failed", 7, "push failed on fixture", None, "merge_refused"),
        (
            "failed",
            7,
            "no_commit: push fix left HEAD at fixture-head: pre-push: fixture scrub hit",
            None,
            "merge_refused",
        ),
        (
            "failed",
            7,
            "no_commit: writer left HEAD at fixture-head",
            None,
            "worker_crash",
        ),
        ("failed", 7, "", Some("fixture-head"), "merge_refused"),
        ("failed", 7, "unexpected failure", None, "worker_crash"),
        ("failed", 10, "unexpected failure", None, "worker_crash"),
        ("failed", 1, "quota_limited: fixture", None, "usage_limit"),
        ("timeout", 1, "", None, "timeout"),
    ];
    for (status, code, reason, pending, expected) in cases {
        let mut record = json!({"run_kind":"native-codex", "status":status, "exit_code":code,
            "reason":reason});
        if let Some(head) = pending {
            record["push_pending"] = json!(head);
        }
        let row = project_fixture(record);
        assert_eq!(
            row["exit_class"], expected,
            "{status} {code} {reason} {pending:?}"
        );
    }

    let row = project_fixture(json!({"status":"failed", "exit_code":11}));
    assert_eq!(row["exit_class"], "worker_crash");
}

/// The batch lifecycle saves a terminal reason and a pointer to the separate step log.
#[test]
fn native_batch_step_failures_use_the_saved_reason() {
    for (reason, expected) in [
        (
            "git exited 1: pre-push: fixture scrub hit\nerror: failed to push some refs to 'fixture'",
            "merge_refused",
        ),
        ("plangraph fast-checks failed (exit status: 1):\nfixture check failed", "check_fail"),
        ("fast_checks_busy: fixture", "outage"),
        ("worktree is not at fixture-head", "worker_crash"),
        ("git exited 1: fatal: invalid reference", "worker_crash"),
    ] {
        let row = project_fixture(json!({
            "run_kind":"native-codex", "status":"failed", "exit_code":4,
            "batch_steps_file":"fixture-steps.json", "reason":reason, "error":reason,
        }));
        assert_eq!(row["exit_class"], expected, "{reason}");
    }
}
