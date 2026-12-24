//! The upload step's report: what the next queue entry reads, and what a report that went wrong leaves.
use super::{expand, json, root, step_outputs, steps, workflow, write};
use super::{Stack, HAND_OVER_STEP, UNLISTED, WORKFLOW};
use std::fs;

/// The name GitHub reports for the step after the upload, filled from the workflow with these outputs.
pub(super) fn reported(id: &str, digest: &str) -> String {
    let workflow = workflow();
    let select = steps(&workflow["jobs"]["select"]);
    let upload = select
        .iter()
        .position(|step| step["name"] == HAND_OVER_STEP)
        .unwrap();
    let outputs = [("artifact-id", id), ("artifact-digest", digest)];
    expand(
        select[upload + 1]["name"].as_str().unwrap(),
        &step_outputs("hand-over", outputs),
    )
}

/// The report is best effort: select stays green when it fails, and what it leaves unread is compiled over.
#[test]
fn a_failing_report_leaves_select_green_and_the_program_is_compiled() {
    let workflow = workflow();
    let report = steps(&workflow["jobs"]["select"])
        .into_iter()
        .find(|step| step["id"] == "report-hand-over")
        .unwrap();
    assert_eq!(report["continue-on-error"], true);
    assert_eq!(report["timeout-minutes"], 1);
    // Nothing of the run waits on it.
    let text = fs::read_to_string(root().join(WORKFLOW)).unwrap();
    assert!(!text.contains("steps.report-hand-over"));

    let stack = Stack::new(&[UNLISTED]);
    let records = stack.records();
    // What the jobs list can hold for a report that went wrong: no success, or no filled name.
    for (case, at, value) in [
        ("failed", "/job/steps/2/conclusion", json!("failure")),
        (
            "name never filled",
            "/job/steps/2/name",
            report["name"].clone(),
        ),
        ("no name", "/job/steps/2/name", json!("Run true")),
    ] {
        let mut changed = records.clone();
        *changed.said.pointer_mut(at).expect(at) = value;
        stack.serve(&changed);
        let outcome = stack.step("select");
        outcome.assert_compiled(case);
        assert!(!outcome.calls.contains("artifacts"), "{}", outcome.calls);
    }
}

/// A later upload under the same name gets a new id: only the reported one is ever asked for.
#[test]
fn a_later_upload_under_the_same_name_is_never_asked_for() {
    let stack = Stack::new(&[UNLISTED]);
    let mut records = stack.records();
    let mut later = records.said["artifact"].clone();
    // The overwrite removed artifact 31; artifact 32 has its name, run and commit.
    records.said["artifact"] = json!(null);
    records.zip = None;
    stack.serve(&records);
    let replacement = stack.artifact("#!/bin/sh\n: replaced\n");
    later["id"] = json!(32);
    later["digest"] = json!(format!("sha256:{}", stack.digest(&replacement)));
    let fixture = &stack.fixture;
    write(&fixture.path("artifacts/32.zip"), replacement);
    write(&fixture.path("later_artifact.json"), later.to_string());
    let list = json!({"artifacts": [later]});
    write(&fixture.path("later_list.json"), list.to_string());

    let outcome = stack.step("select");
    outcome.assert_compiled("replaced by a later upload");
    let calls = &outcome.calls;
    assert!(calls.contains("actions/artifacts/31 "), "{calls}");
    assert!(!calls.contains("artifacts/32"), "{calls}");
    assert!(!calls.contains("artifacts?"), "{calls}");
    assert!(!calls.contains("actions/runs/7/artifacts"), "{calls}");
}
