use super::{dry_run, run_prepared};
use serde_json::{json, Value};
use std::{fs, process::Output};

/// Build the original fixture lane with the Keeper fields used by the batch.
pub(super) fn lane() -> Value {
    json!({
        "project": "demo", "id": "B", "title": "batched lane", "kind": "lane",
        "track": "T0", "owner": "tester", "estimate_h": 1, "depends_on": [],
        "done_criteria": "criteria", "evidence_kinds": ["decision"],
        "review_tier": "none", "operator": false,
        "note": "no deploy needed: test fixture"
    })
}

/// Retain the valid operations before and after a refused operation.
pub(super) fn batch_ops() -> Vec<Value> {
    vec![
        json!({"op": "create", "item": [lane(), {
            "project": "demo", "id": "GOAL", "title": "goal", "kind": "goal",
            "track": "T0", "owner": "tester", "estimate_h": 1,
            "depends_on": ["demo:B"], "done_criteria": "criteria",
            "evidence_kinds": ["any"], "operator": false
        }]}),
        json!({"op": "edit", "key": "demo:B", "fields": {"title": "edited by batch"}}),
        json!({"op": "legacy_state", "key": "demo:B", "state": "claimed", "note": "router batch"}),
        json!({"op": "add_evidence", "key": "demo:B", "kind": "decision", "ref": {"id": "D-9"}}),
        json!({"op": "close_on_decision", "key": "demo:B"}),
        json!({"op": "cancel", "key": "demo:GOAL", "reason": "superseded"}),
    ]
}

/// Assert the exit code and diagnostics from stdout, where resume hints are emitted.
pub(super) fn report(output: &Output, code: i32, expected: &[&str]) -> String {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    let stdout = String::from_utf8(output.stdout.clone()).unwrap();
    for message in expected {
        assert!(
            stdout.contains(message),
            "missing {message:?} in {output:?}"
        );
    }
    stdout
}

/// Dry-run the shipped batch and the exact source bytes covered by its pin.
#[test]
fn batch_dry_runs_with_pinned_source() {
    let output = run_prepared(Vec::new(), Some("--dry-run"), &[], |root| {
        fs::write(
            root.join("batch.yaml"),
            include_bytes!("../../../../examples/batch/demo-batch.yaml"),
        )
        .unwrap();
        fs::write(
            root.join("demo-source.md"),
            include_bytes!("../../../../examples/batch/demo-source.md"),
        )
        .unwrap();
    });
    report(
        &output,
        0,
        &[
            "behind origin/main: 0",
            "dry run: cancel 1, create 1, priority 1",
        ],
    );
}

/// The compatibility script makes an offline plan with the original indexes and performs no apply.
#[test]
fn offline_batch_reports_the_plan_and_refuses_invalid_keys() {
    let output = dry_run(batch_ops(), Some("--dry-run"), &[]);
    report(
        &output,
        0,
        &[
            "behind origin/main: 0",
            "plan 5 close_on_decision demo:B",
            "plan 6 cancel demo:GOAL",
            "dry run:",
            "no calls made",
        ],
    );
    let invalid = dry_run(
        vec![json!({"op": "edit", "key": "novote", "fields": {"title": "x"}})],
        Some("--dry-run"),
        &[],
    );
    report(
        &invalid,
        1,
        &[
            "op 1 edit novote: error",
            "project:ID",
            "resume with --from 1",
            "nothing applied",
        ],
    );
}

/// The compatibility tool refuses a selected source with the wrong pin before any request.
#[test]
fn dry_run_sha_mismatch_refused() {
    let output = run_prepared(batch_ops(), Some("--dry-run"), &[], |root| {
        fs::write(
            root.join("source.txt"),
            "changed after the batch was written",
        )
        .unwrap();
    });
    report(&output, 1, &["sha256 mismatch", "refusing before any call"]);
}

/// A successful queue-mode dry run leaves its queue path untouched.
#[test]
fn dry_run_writes_nothing_to_the_queue() {
    let queue = tempfile::tempdir().unwrap();
    let path = queue.path().join("pending");
    let output = dry_run(
        batch_ops(),
        Some("--dry-run"),
        &[
            "--queue-file",
            path.to_str().unwrap(),
            "--queue-line",
            "LIVE x",
        ],
    );
    let stdout = report(&output, 0, &["dry run:"]);
    assert!(!path.exists());
    assert!(!stdout.contains("queue: appended"), "{output:?}");
}

/// All local validation finishes before the valid prefix can apply.
#[test]
fn dry_run_refuses_late_bad_entries_and_reports_a_resume_hint() {
    let prefix = json!({"op": "create", "item": lane()});
    let output = dry_run(
        vec![prefix.clone(), json!(["not", "a", "mapping"])],
        Some("--dry-run"),
        &[],
    );
    report(
        &output,
        1,
        &["op 2", "resume with --from 2", "nothing applied"],
    );
    assert!(
        !String::from_utf8_lossy(&[&output.stdout[..], &output.stderr[..]].concat())
            .contains("Traceback")
    );

    let mut ops = vec![prefix; 6];
    ops.push(json!({"op": "edit", "key": "novote", "fields": {"title": "x"}}));
    let output = dry_run(ops, Some("--dry-run"), &[]);
    report(
        &output,
        1,
        &[
            "op 7 edit novote: error",
            "resume with --from 7",
            "project:ID",
        ],
    );
}

/// Batch keys match to the end of input, including a trailing newline.
#[test]
fn dry_run_refuses_keys_with_trailing_newlines() {
    let output = dry_run(
        vec![json!({"op": "edit", "key": "demo:A\n", "fields": {"title": "x"}})],
        Some("--dry-run"),
        &[],
    );
    report(
        &output,
        1,
        &["op 1 edit demo:A", r"key 'demo:A\n' must be 'project:ID'"],
    );
}

/// A valid integer priority passes at its original operation index.
#[test]
fn dry_run_validates_priority_op() {
    let mut ops = batch_ops();
    ops.truncate(2);
    ops.push(json!({"op": "priority", "key": "demo:B", "priority": 5}));
    for invalid in [json!("x"), json!(true), Value::Null] {
        let mut invalid_ops = ops.clone();
        invalid_ops[2]["priority"] = invalid;
        let output = dry_run(invalid_ops, Some("--dry-run"), &[]);
        report(&output, 1, &["op 3 priority demo:B: error"]);
    }
    let output = dry_run(ops, Some("--dry-run"), &[]);
    report(&output, 0, &["plan 3 priority demo:B"]);
}
