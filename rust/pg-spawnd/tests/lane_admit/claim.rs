#[path = "claim_fixture.rs"]
mod fixture;

use fixture::{Fixture, OWN, SESSION};
use serde_json::{json, Value};
use std::fs;

/// A foreign epoch cannot admit a fresh writer for that item.
#[test]
fn a_supervisor_whose_key_is_claimed_is_refused_before_its_writer_starts() {
    let fixture = Fixture::new();
    let result = fixture.launch();
    result.assert_exit(0);
    assert_eq!(fixture.record()["status"], "refused");
    fixture.assert_collision("demo:A");
    assert!(fixture.record()["session_id"].is_null());
    assert!(!fixture.claims_path().exists());
    assert_eq!(result.calls, ["claim demo:A", "show demo:A"]);
    fixture.assert_no_turn();
}

/// A failed fresh launch returns its newly acquired epoch.
#[test]
fn a_launch_that_fails_after_its_claim_releases_it() {
    let fixture = Fixture::new();
    fixture.claim("demo:A", &json!({"epoch":4}));
    let result = fixture.launch();
    result.assert_exit(0);
    let record = fixture.record();
    assert_ne!(record["status"], "running", "{record}");
    assert_eq!(result.calls, ["claim demo:A", "release demo:A 4"]);
    assert!(!fixture.claims_path().exists());
    fixture.assert_no_turn();
}

/// Keep the existing successful CLI exit with an explicit refused run record.
#[test]
fn a_refused_writer_resume_keeps_the_worktree_it_was_admitted_to() {
    let mut fixture = Fixture::new();
    fixture.held_grants();
    fixture.request["card"]["item_keys"] = json!(["demo:BUSY", OWN, "demo:S"]);
    let prior = fixture.stop(false);
    let grants = fs::read(fixture.claims_path()).unwrap();
    let result = fixture.resume();
    result.assert_exit(0);
    fixture.assert_collision("demo:BUSY");
    let record = fixture.record();
    assert_eq!(record["status"], "refused");
    assert_eq!(record["exit_code"], 5);
    assert_eq!(record["session_id"], SESSION);
    assert_eq!(record["cwd"], prior["cwd"]);
    assert_eq!(result.calls, ["claim demo:BUSY", "show demo:BUSY"]);
    assert_eq!(fs::read(fixture.claims_path()).unwrap(), grants);
    fixture.assert_no_turn();
}

/// A durable resume bit with a receipt still present must revalidate that receipt.
#[test]
fn an_interrupted_handoff_requires_its_receipt_until_the_stop_is_consumed() {
    let mut fixture = Fixture::new();
    fixture.held_grants();
    fixture.request["card"]["effort"] = json!("invalid");
    let prior = fixture.stop(true);
    let receipt = fs::read(fixture.receipt()).unwrap();
    let mut wrong: Value = serde_json::from_slice(&receipt).unwrap();
    wrong["session_id"] = json!("fixture-other-session");
    let wrong = wrong.to_string();
    fs::write(fixture.receipt(), &wrong).unwrap();

    let before = fs::read(&fixture.record_path).unwrap();
    let grants = fs::read(fixture.claims_path()).unwrap();
    let result = fixture.resume();
    result.assert_error("stored session differs from the stopped writer");
    assert!(result.calls.is_empty(), "{:?}", result.calls);
    assert_eq!(fs::read(&fixture.record_path).unwrap(), before);
    assert_eq!(fs::read(fixture.receipt()).unwrap(), wrong.as_bytes());
    assert_eq!(fs::read(fixture.claims_path()).unwrap(), grants);
    fixture.assert_no_turn();

    fs::write(fixture.receipt(), receipt).unwrap();
    let result = fixture.resume();
    result.assert_exit(0);
    assert_eq!(
        result.calls,
        [
            "show demo:A",
            "show demo:S",
            "show demo:P",
            "release demo:A 4"
        ]
    );
    fixture.assert_consumed(&prior);
    assert_eq!(fixture.record()["status"], "failed");
    assert!(!fixture.claims_path().exists());
}

/// The saved record and stop proof survive a failed atomic replacement.
#[test]
fn a_resume_record_write_failure_keeps_the_prior_stop_and_grants() {
    let mut fixture = Fixture::new();
    fixture.held_grants();
    // The record name fits a 255-byte component. Atomic replacement adds a suffix and fails.
    fixture.record_path = fixture.run.join("r".repeat(250));
    fixture.stop(false);
    let before = fs::read(&fixture.record_path).unwrap();
    let receipt = fs::read(fixture.receipt()).unwrap();
    let grants = fs::read(fixture.claims_path()).unwrap();

    let result = fixture.resume();
    result.assert_error("cannot persist writer resume");
    assert!(result.calls.is_empty(), "{:?}", result.calls);
    assert_eq!(fs::read(&fixture.record_path).unwrap(), before);
    assert_eq!(fs::read(fixture.receipt()).unwrap(), receipt);
    assert_eq!(fs::read(fixture.claims_path()).unwrap(), grants);
    fixture.assert_no_turn();
}

/// After consuming the stop, each early exit owns cleanup of both acquired epochs.
#[test]
fn a_consumed_stop_releases_adopted_grants_on_every_pre_turn_exit() {
    for (stage, status, reason) in [
        (
            "host",
            "stopped",
            "PLANGRAPH_NATIVE_REVIEW_CLI must be a non-empty JSON string array",
        ),
        ("configuration", "failed", "effort_invalid:"),
        (
            "base",
            "refused",
            "native writer: base_ref refs/heads/fixture requires base_reason",
        ),
        ("round", "refused", "round_batch_key_invalid:"),
        ("save", "stopped", "invalid steer queue"),
    ] {
        let mut fixture = Fixture::new();
        fixture.held_grants();
        fixture.claim("demo:B", &json!({"epoch":8}));
        fixture.request["card"]["item_keys"] = json!([OWN, "demo:B", "demo:S"]);
        match stage {
            "host" => fixture.review_cli = "[]",
            "configuration" => fixture.request["card"]["effort"] = json!("invalid"),
            "round" => fixture.request["card"]["batch_key"] = json!(false),
            "save" => fs::write(fixture.run.join("steer.json"), "broken").unwrap(),
            _ => (),
        }
        let mut prior = fixture.stop(false);
        if stage == "base" {
            prior["base_ref"] = json!("refs/heads/fixture");
            fixture.write_record(&prior);
        }
        let result = fixture.resume();
        assert_eq!(
            result.calls,
            [
                "show demo:A",
                "claim demo:B",
                "show demo:S",
                "show demo:P",
                "release demo:A 4",
                "release demo:B 8"
            ],
            "{stage}"
        );
        fixture.assert_consumed(&prior);
        let record = fixture.record();
        assert_eq!(record["status"], status, "{stage}: {record}");
        if status == "stopped" {
            result.assert_error(reason);
            prior["landing_resume"] = json!(true);
            assert_eq!(record, prior, "{stage}");
        } else {
            result.assert_exit(0);
            assert_eq!(record["exit_code"], 5, "{stage}");
            assert!(
                record["reason"].as_str().unwrap().starts_with(reason),
                "{stage}: {record}"
            );
        }
        assert!(!fixture.claims_path().exists(), "{stage}");
    }
}

/// A replay with the marker gone still owns cleanup and must preserve refused proof.
#[test]
fn replay_of_a_consumed_stop_keeps_proof_if_keeper_refuses_release() {
    let mut fixture = Fixture::new();
    fixture.held_grants();
    fixture.request["card"]["effort"] = json!("invalid");
    let prior = fixture.stop(true);
    fs::remove_file(fixture.receipt()).unwrap();
    fixture.release(
        "demo:A",
        &json!({"error":"conflict","msg":"fixture release refused"}),
    );

    let refused = fixture.resume();
    refused.assert_exit(0);
    assert_eq!(
        refused.calls,
        [
            "show demo:A",
            "show demo:S",
            "show demo:P",
            "release demo:A 4"
        ]
    );
    assert!(
        refused
            .stderr
            .contains("claim on demo:A stays until its lease ends"),
        "{}",
        refused.stderr
    );
    assert_eq!(fixture.record()["status"], "failed");
    assert_eq!(fixture.claims(), json!({"demo:A":4}));
    fixture.assert_consumed(&prior);

    fixture.release("demo:A", &json!({}));
    let retried = fixture.resume();
    retried.assert_exit(0);
    assert_eq!(retried.calls, refused.calls);
    assert_eq!(fixture.record()["status"], "failed");
    assert!(!fixture.claims_path().exists());
    fixture.assert_consumed(&prior);
}

/// The next cooperative stop returns responsibility for the saved grants to the run.
#[test]
fn a_resumed_supervisor_that_stops_again_keeps_its_owned_grant() {
    let mut fixture = Fixture::new();
    fixture.held_grants();
    let head = fixture.git_worktree();
    let prior = fixture.stop(true);
    let receipt = fixture.stop_again_during_show(&head);
    let grants = fs::read(fixture.claims_path()).unwrap();

    let result = fixture.resume();
    result.assert_exit(0);
    assert_eq!(result.calls, ["show demo:A", "show demo:S", "show demo:P"]);
    let record = fixture.record();
    assert_eq!(record["status"], "stopped", "{record}");
    assert_eq!(record["reason"], "writer stopped after landing");
    assert_eq!(record["exit_code"], 10);
    assert_eq!(record["landing_resume"], true);
    assert_eq!(record["session_id"], SESSION);
    assert_eq!(record["cwd"], prior["cwd"]);
    assert_eq!(record["final_head"], head);
    assert_eq!(fs::read(fixture.receipt()).unwrap(), receipt);
    assert_eq!(fs::read(fixture.claims_path()).unwrap(), grants);
    assert_eq!(
        fs::metadata(fixture.run.join("native.log")).map_or(0, |file| file.len()),
        0
    );
    fixture.assert_worktree();
}

/// A successfully completed resume never returns the launcher or scope parent's epochs.
#[test]
fn a_completed_resume_releases_only_its_own_grant() {
    let mut fixture = Fixture::new();
    fixture.held_grants();
    let head = fixture.git_worktree();
    fixture.stamp(&head);
    let mut prior = fixture.stop(false);
    prior["push_pending"] = json!(head);
    prior["review"] = json!({"verdict":"ACCEPT","head":head});
    fixture.write_record(&prior);

    let result = fixture.resume();
    result.assert_exit(0);
    assert_eq!(
        result.calls,
        [
            "show demo:A",
            "show demo:S",
            "show demo:P",
            "release demo:A 4"
        ]
    );
    let record = fixture.record();
    assert_eq!(record["status"], "completed", "{record}");
    assert_eq!(record["exit_code"], 0);
    assert_eq!(record["status_line"], "DONE");
    assert_eq!(record["final_head"], head);
    assert!(record["push_pending"].is_null());
    assert!(!fixture.claims_path().exists());
    fixture.assert_consumed(&prior);
}
