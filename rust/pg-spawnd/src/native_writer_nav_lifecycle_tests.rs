use super::{fake, run, run_resume, Fake};
use crate::native_writer::nav::CONTEXT_REFUSED;
use serde_json::json;

#[test]
fn prepares_commit_keyed_context_before_turn() {
    // The index of the admitted base is in the saved record before the first turn; the
    // relaunch after a killed turn refreshes the base and rebuilds the index for it first.
    let mut driver = Fake {
        failures: 1,
        index: true,
        ..fake()
    };
    let record = run(&mut driver, json!({"run_id":"run-fixture"}), "brief");
    assert_eq!(record["exit_code"], 0);
    assert_eq!(driver.contexts, ["base", "fresh-base"]);
    assert_eq!(
        driver.turn_indexes,
        [
            json!({"index_identity":"idx-base", "index_commit":"base"}),
            json!({"index_identity":"idx-fresh-base", "index_commit":"fresh-base"}),
        ]
    );
    assert_eq!(record["nav_index"]["index_commit"], record["base_sha"]);

    // A failed build refuses before any writer turn and names the reason in the record.
    let mut driver = Fake {
        index: true,
        context_error: true,
        ..fake()
    };
    let record = run(&mut driver, json!({}), "brief");
    assert!(driver.calls.is_empty());
    assert_eq!(record["exit_code"], 5);
    assert_eq!(record["status"], "failed");
    assert_eq!(
        record["reason"],
        format!("{CONTEXT_REFUSED}: unresolved reference demo.rs::gone")
    );
    assert_eq!(record["nav_index"]["index_commit"], "base");

    // A failed build for the refreshed base of a relaunch refuses before the second turn (exit 9).
    let mut driver = Fake {
        failures: 1,
        index: true,
        context_fail_from: Some(2),
        head_after_refresh: Some("merged-head"),
        ..fake()
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(driver.calls.len(), 1);
    assert_eq!(driver.contexts, ["base", "fresh-base"]);
    assert_eq!(record["exit_code"], 9);
    assert_eq!(record["result"], "BLOCKED");
    assert_eq!(
        record["reason"],
        format!("{CONTEXT_REFUSED}: unresolved reference demo.rs::gone")
    );
    assert_eq!(record["nav_index"]["index_commit"], "fresh-base");
    assert!(record["nav_index"]["refused"].is_string());
    assert_eq!(
        record["pipeline_progress"],
        json!({"stage":"committed", "head":"merged-head"})
    );

    // A host without an index builder still runs the turn and says why it has no index.
    let mut driver = fake();
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 0);
    assert!(record["nav_index"]["unavailable"].is_string());
}

/// A prompt-file resume preserves the reviewed head throughout an unchanged turn.
#[test]
fn prompt_resume_preserves_verified_pipeline_progress() {
    assert_resume_progress(false);
}

/// A saved-request resume preserves the reviewed head throughout an unchanged turn.
#[test]
fn saved_request_resume_preserves_verified_pipeline_progress() {
    assert_resume_progress(true);
}

/// Exercise the supervisor paths with the record each resume command reopens.
fn assert_resume_progress(saved_request: bool) {
    let mut driver = Fake {
        head_script: vec!["reviewed-head"],
        no_push_target: true,
        ..fake()
    };
    let progress = json!({"stage":"reviewed", "head":"reviewed-head"});
    let mut record = json!({
        "base_sha":"base", "session_id":"same-session", "pipeline_progress":progress,
        "review":{"head":"reviewed-head", "verdict":"ACCEPT", "accepted_at":1.0}
    });
    let ended = if saved_request {
        record["landing_resume"] = json!(true);
        record["final_head"] = json!("reviewed-head");
        run(&mut driver, record, "brief")
    } else {
        record["resume_from"] = json!({"head":"reviewed-head"});
        run_resume(&mut driver, record, "same-session", "brief")
    };
    assert_eq!(driver.turn_progress, std::slice::from_ref(&progress));
    assert_eq!(ended["exit_code"], 0, "{ended}");
    assert_eq!(ended["pipeline_progress"], progress);
    assert_eq!(ended["final_head"], "reviewed-head");
}
