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

/// A cancelled run can end before the launcher has written an attempt or chosen leg.
#[test]
fn a_leg_in_flight_is_recorded_as_the_path() {
    let record = json!({
        "status":"cancelled", "exit_code":1, "attempts":[], "chosen_leg":null,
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

/// Classify native exits from their saved status, code and reason, with the generic rules as fallback.
#[test]
fn native_exit_codes_name_their_outcome() {
    let cases = [
        ("stopped", 10, "stop requested", None, "cancelled"),
        ("completed", 0, "", None, "ok"),
        ("failed", 11, "", None, "usage_limit"),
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
        ("failed", 7, "", Some("fixture-head"), "merge_refused"),
        ("failed", 7, "unexpected failure", None, "worker_crash"),
        ("failed", 10, "unexpected failure", None, "worker_crash"),
        ("failed", 1, "quota_limited: fixture", None, "usage_limit"),
        ("timeout", 1, "", None, "timeout"),
    ];
    for (status, code, reason, pending, expected) in cases {
        let record = json!({"run_kind":"native-codex", "status":status, "exit_code":code,
            "reason":reason, "push_pending":pending});
        let row = project_fixture(record);
        assert_eq!(
            row["exit_class"], expected,
            "{status} {code} {reason} {pending:?}"
        );
    }

    let row = project_fixture(json!({"status":"failed", "exit_code":11}));
    assert_eq!(row["exit_class"], "worker_crash");
}
