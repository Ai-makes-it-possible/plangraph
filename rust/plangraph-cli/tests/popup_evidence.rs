use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

/// A synthetic fault in one observed invocation and its matching dump and process chain.
fn manifest() -> Value {
    let window = json!({"start":"2026-01-01T00:00:00Z","end":"2026-01-01T00:02:00Z"});
    let process = json!({"pid":42,"started_at":"2026-01-01T00:00:30Z"});
    let fault = json!({
        "process":process,"at":"2026-01-01T00:01:00Z","image":"python.exe",
        "module":"example.dll","exception_code":3221225477_u32
    });
    let baseline = json!({
        "workload":{"id":"trigger","version":"v1","argv_sha256":"a".repeat(64)},
        "window":window,"invocations":2,"observation_complete":true,
        "collection_evidence_id":"collection-baseline","matching_popups":1,"completed":false
    });
    let mut replay = baseline.clone();
    replay["window"] = json!({"start":"2026-01-02T00:00:00Z","end":"2026-01-02T00:02:00Z"});
    replay["collection_evidence_id"] = json!("collection-replay");
    replay["matching_popups"] = json!(0);
    replay["completed"] = json!(true);
    json!({
        "schema":1,"baseline":baseline,"replay":replay,
        "popups":[{"fault":fault,"invocation":window,"evidence_id":"popup-1",
            "service":{"outcome":"normal_teardown","evidence_id":"service-1"}}],
        "dumps":[{"fault":fault,"evidence_id":"dump-1"}],
        "ancestry":[{"evidence_id":"ancestry-1","complete":true,"chain":[
            {"process":process,"image":"PYTHON.EXE","ended_at":"2026-01-01T00:01:01Z","role":"other"},
            {"process":{"pid":41,"started_at":"2025-12-31T23:00:00Z"},
                "image":"opencode.exe","ended_at":null,"role":"opencode_serve"}
        ]}],
        "change":{"configuration_id":"change-1","rollback_verification_id":"rollback-1"}
    })
}

/// A synthetic comparison with complete observation for the two groups and both weeks.
fn comparison() -> Value {
    let baseline = json!({
        "cohort":"control","revision":"control-v1",
        "window":{"start":"2026-01-01T00:00:00Z","end":"2026-01-08T00:00:00Z"},
        "coverage":{"workload":"workload-control","process":"process-control",
            "popups":"popups-control","missing_intervals":[]},
        "monitored_workloads":3,
        "process_groups":[{"group":"serve","creations":168,"creations_per_hour":1.0},
            {"group":"other","creations":336,"creations_per_hour":2.0}],
        "browser_popups":2,"python_popups":1
    });
    let mut intervention = baseline.clone();
    intervention["cohort"] = json!("intervention");
    intervention["revision"] = json!("intervention-v1");
    intervention["window"] = json!({"start":"2026-01-08T00:00:00Z","end":"2026-01-15T00:00:00Z"});
    intervention["browser_popups"] = json!(3);
    intervention["python_popups"] = json!(0);
    json!({"schema":1,"evidence_id":"a14-week","baseline":baseline,"intervention":intervention})
}

/// Install a comparison and bind the manifest link to its exact bytes.
fn link(dir: &Path, manifest: &mut Value, comparison: &Value) {
    let bytes = serde_json::to_vec(comparison).unwrap();
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    fs::write(dir.join("comparison.json"), bytes).unwrap();
    manifest["comparison"] = json!({"file":"comparison.json","sha256":sha256});
}

/// Exercise the shipped CLI and read its one structured result.
fn run(dir: &Path, manifest: &Value) -> (i32, Value) {
    fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["evidence", "windows-popup-check"])
        .arg(dir)
        .output()
        .unwrap();
    let result = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "expected a structured popup result: {error}; stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().unwrap(), result)
}

/// Check that a failed replay check includes a reason while preserving the comparison.
fn pending(dir: &Path, input: &Value, reason: &str) {
    let (code, result) = run(dir, input);
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["workload"]["status"], "pending", "{result}");
    assert_eq!(result["workload"]["reason"], reason, "{result}");
    assert_eq!(result["comparison"]["status"], "verified", "{result}");
}

/// Check a pending comparison while retaining the replay receipt.
fn comparison_pending(dir: &Path, input: &Value, reason: &str) {
    let (code, result) = run(dir, input);
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["comparison"]["status"], "pending", "{result}");
    assert_eq!(result["comparison"]["reason"], reason, "{result}");
    assert_eq!(result["workload"]["status"], "verified", "{result}");
}

#[test]
fn popup_evidence_requires_same_trigger_and_correlated_fault() {
    let dir = tempfile::tempdir().unwrap();
    let mut input = manifest();
    link(dir.path(), &mut input, &comparison());
    let (code, result) = run(dir.path(), &input);
    assert_eq!(code, 0, "{result}");
    let fault = &result["workload"]["faults"][0];
    assert_eq!(fault["module"], "example.dll");
    assert_eq!(fault["dump_evidence_id"], "dump-1");
    assert_eq!(fault["ancestry_evidence_id"], "ancestry-1");
    assert_eq!(fault["opencode_serve_ancestor"], true);
    assert_eq!(fault["service"]["outcome"], "normal_teardown");

    let wrong_start = json!("2026-01-01T00:00:31Z");
    #[rustfmt::skip]
    let cases = [
        ("/dumps/0/fault/process/started_at", wrong_start.clone(), "dump_correlation"),
        ("/dumps/0/fault/module", json!("other.dll"), "dump_correlation"),
        ("/dumps/0/fault/exception_code", json!(1), "dump_correlation"),
        ("/dumps", json!([]), "dump_correlation"),
        ("/dumps", json!([input["dumps"][0], input["dumps"][0]]), "dump_correlation"),
        ("/ancestry/0/chain/0/process/started_at", wrong_start, "ancestry_correlation"),
        ("/ancestry/0/chain/0/ended_at", json!("2026-01-01T00:00:55Z"), "ancestry_correlation"),
        ("/ancestry/0/chain/1/ended_at", json!("2026-01-01T00:00:29Z"), "ancestry_correlation"),
        ("/popups/0/invocation/end", json!("2026-01-01T00:00:50Z"), "trigger_correlation"),
        ("/popups/0/fault/image", json!("chrome-headless.exe"), "trigger_correlation"),
        ("/baseline/matching_popups", json!(2), "trigger_correlation"),
    ];
    for (field, value, reason) in cases {
        let mut bad = input.clone();
        *bad.pointer_mut(field).unwrap() = value;
        pending(dir.path(), &bad, reason);
    }
    input["ancestry"][0]["chain"][1]["role"] = json!("other");
    let (code, result) = run(dir.path(), &input);
    assert_eq!(code, 0, "{result}");
    let fault = &result["workload"]["faults"][0];
    assert_eq!(fault["opencode_serve_ancestor"], false);
}

#[test]
fn popup_evidence_rejects_recurrence_or_missing_collection() {
    let dir = tempfile::tempdir().unwrap();
    let mut input = manifest();
    link(dir.path(), &mut input, &comparison());
    let (code, result) = run(dir.path(), &input);
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["workload"]["replay"]["matching_popups"], 0);
    assert_eq!(result["workload"]["replay"]["invocations"], 2);
    assert_eq!(
        result["workload"]["change"]["rollback_verification_id"],
        "rollback-1"
    );

    #[rustfmt::skip]
    let cases = [
        ("/replay/matching_popups", json!(1), "recurrence"),
        ("/replay/window/end", json!("2026-01-02T00:01:59Z"), "replay_coverage"),
        ("/replay/invocations", json!(1), "replay_coverage"),
        ("/replay/completed", json!(false), "replay_coverage"),
        ("/replay/workload/argv_sha256", json!("b".repeat(64)), "workload_mismatch"),
        ("/replay/workload/version", json!("v2"), "workload_mismatch"),
        ("/baseline/collection_evidence_id", Value::Null, "collection_coverage"),
        ("/replay/collection_evidence_id", json!(""), "collection_coverage"),
        ("/replay/observation_complete", json!(false), "collection_coverage"),
        ("/change/rollback_verification_id", json!(""), "missing_rollback"),
    ];
    for (field, value, reason) in cases {
        let mut bad = input.clone();
        *bad.pointer_mut(field).unwrap() = value;
        pending(dir.path(), &bad, reason);
    }
}

#[test]
fn popup_evidence_links_a14_comparison_week() {
    let dir = tempfile::tempdir().unwrap();
    let mut input = manifest();
    let summary = comparison();
    link(dir.path(), &mut input, &summary);
    let (code, result) = run(dir.path(), &input);
    assert_eq!(code, 0, "{result}");
    let receipt = &result["comparison"];
    assert_eq!(receipt["status"], "verified");
    assert_eq!(receipt["evidence_id"], "a14-week");
    assert_eq!(receipt["baseline"]["python_popups"], 1);
    assert_eq!(receipt["intervention"]["browser_popups"], 3);
    assert_eq!(receipt["intervention"]["python_popups"], 0);
    let intervention = &receipt["intervention"];
    assert_eq!(intervention["coverage"]["process"], "process-control");
    assert_eq!(intervention["process_groups"][0]["creations"], 168);
    assert_eq!(intervention["process_groups"][0]["creations_per_hour"], 1.0);

    fs::write(dir.path().join("comparison.json"), "{}").unwrap();
    comparison_pending(dir.path(), &input, "comparison_digest");

    #[rustfmt::skip]
    let cases = [
        ("/intervention/coverage/missing_intervals", json!([summary["intervention"]["window"]])),
        ("/intervention/process_groups/0/creations_per_hour", json!(0)),
        ("/intervention/process_groups/0/group", json!("different")),
        ("/baseline/monitored_workloads", json!(0)),
    ];
    for (field, value) in cases {
        let mut incomplete = summary.clone();
        *incomplete.pointer_mut(field).unwrap() = value;
        link(dir.path(), &mut input, &incomplete);
        comparison_pending(dir.path(), &input, "comparison_coverage");
    }

    for file in ["missing.json", "../comparison.json", "."] {
        input["comparison"]["file"] = json!(file);
        comparison_pending(dir.path(), &input, "comparison_unreadable");
    }
    input["comparison"] = json!(false);
    comparison_pending(dir.path(), &input, "comparison_schema");
    input.as_object_mut().unwrap().remove("comparison");
    comparison_pending(dir.path(), &input, "comparison_missing");
}
