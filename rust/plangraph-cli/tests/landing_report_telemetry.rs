//! Exercise the same report renderer that serves the installed landing CLI.
use serde_json::{json, Value};
#[path = "landing_report_telemetry/historical.rs"]
mod historical;
#[path = "landing_report_telemetry/live.rs"]
mod live;
use live::replay_live;
use std::{
    io::Write,
    process::{Command, Stdio},
};

/// Give the CLI an isolated stdin fixture and parse its report.
fn replay(fixture: &Value) -> Value {
    let output = run_fixture(fixture);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Drive stdin replay so the refusal cases can inspect the actual CLI exit.
fn run_fixture(fixture: &Value) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "landing",
            "report",
            "example/repo",
            "--telemetry",
            "--fixture",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(fixture.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// A trace without observed timing keeps elapsed and idle explicitly unknown.
#[test]
fn telemetry_replays_duplicate_pending_and_terminal_observations_once() {
    let head = "a".repeat(40);
    let row = json!({"repo":"example/repo","batch_key":"one","head":head,
        "stage":"review","attempt":1,"started_at_ms":1000,"ended_at_ms":null,"result":"pending"});
    let mut done = row.clone();
    done["ended_at_ms"] = json!(2000);
    done["result"] = json!("ok");
    let mut conflict = done.clone();
    conflict["ended_at_ms"] = json!(2100);
    let mut pending = row.clone();
    pending["attempt"] = json!(2);
    let mut terminal = done.clone();
    terminal["attempt"] = json!(2);
    let reference = json!({"kind":"stage","source":"stages.json","id":"review"});
    let mut enriched = terminal.clone();
    enriched
        .as_object_mut()
        .unwrap()
        .extend(reference.as_object().unwrap().clone());
    enriched["producer_run"] = json!("review-two");
    let job = json!({"repo":"example/repo","batch_key":"one","head":head,"run_id":7,
        "attempt":1,"job_id":3,"name":"ci-gate","started_at_ms":1000,"ended_at_ms":2000,
        "conclusion":"success","run_conclusion":"success"});
    let mut enriched_job = job.clone();
    enriched_job["duration_ms"] = json!(1000);
    let fixture = json!({
        "version":1,"repo":"example/repo","index":{"version":1,"traces":[
            {"batch_key":"one","heads":[head],"receipts":[reference,{"kind":"ci","source":"missing.json","id":"absent"}]}
        ]},"landing":{"one":{"stages":[row,row,done,conflict,pending,terminal,terminal],"jobs":[job,enriched_job,job],"accepts":[]}},
        "attempts":{"rows":[]},"receipts":[enriched]
    });
    let report = replay(&fixture);
    let trace = &report["traces"][0];
    assert_eq!(trace["conflicts"], 1);
    assert_eq!(trace["known_stage_ms"], 1000);
    assert_eq!(trace["stage_ms"]["review"], 1000);
    assert_eq!(trace["stages"].as_array().unwrap().len(), 1);
    assert_eq!(trace["stages"][0]["producer_run"], "review-two");
    assert_eq!(trace["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(trace["sources"], json!([reference]));
    assert_eq!(
        trace["missing_receipts"],
        json!([{"kind":"ci","source":"missing.json","id":"absent"}])
    );
    assert_eq!(trace["ready_to_green_ms"], Value::Null);
    assert_eq!(trace["idle_ms"], Value::Null);
}

/// Preserve historical CI attempt identities and compare both recorded-plan work modes.
#[test]
fn telemetry_replays_historical_attempts_and_both_current_work_modes() {
    let history = replay(&historical::fixture());
    let traces = history["traces"].as_array().unwrap();
    assert_eq!(traces.len(), 2);
    historical::assert_replay(traces);

    let mut fixture: Value =
        serde_json::from_str(include_str!("fixtures/landing_report_work_modes.json")).unwrap();
    let alert = fixture["receipts"][1].clone();
    fixture["receipts"].as_array_mut().unwrap().push(alert);
    let result = replay(&fixture);
    let traces = result["traces"].as_array().unwrap();
    assert_eq!(traces[0]["work_mode"], "piecewise");
    assert_eq!(traces[1]["work_mode"], "batch");
    assert_eq!(result["uncovered_modes"], json!([]));
    for row in traces {
        assert_eq!(row["ready_to_green_ms"], 3000);
        assert_eq!(row["known_stage_ms"], 2900);
        assert_eq!(row["stage_ms"]["write"], 100);
        assert!(row["stages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|stage| stage["stage"] == "review"
                && stage["batch_key"].as_str().unwrap().starts_with("demo:")));
        assert_eq!(row["ci_critical_path"][0]["jobs"][0]["name"], "ci-gate");
        assert_eq!(row["alerts"][0]["action"], "notify");
        assert_eq!(row["alerts"].as_array().unwrap().len(), 1);
        assert_eq!(row["slowest_stage"], json!(["ci", 2500]));
        assert_eq!(
            row["ci_critical_path"][0]["jobs"].as_array().unwrap().len(),
            1
        );
        assert_eq!(row["ci_critical_path"][0]["jobs"][0]["job_id"], 1);
        assert_eq!(row["idle_ms"], 100);
        assert_eq!(row["unresolved_ms"], 100);
        assert_eq!(row["decision_wait_ms"], 400);
        assert_eq!(row["attempts"][0]["usage"]["tokens_out"], 18);
        assert_eq!(row["sources"].as_array().unwrap().len(), 3);
        assert!(row["missing"].as_array().unwrap().is_empty(), "{row}");
    }
    let mut no_usage = fixture;
    no_usage["attempts"]["rows"] = json!([]);
    let without_usage = replay(&no_usage);
    assert_eq!(without_usage["traces"][0]["work_mode"], "piecewise");
    assert_eq!(
        without_usage["traces"][0]["attempts"][0]["usage"],
        Value::Null
    );
    assert_eq!(
        without_usage["traces"][0]["attempts"][0]["usage_missing"],
        "attempt_telemetry_unobserved"
    );
}

/// Restrict last-ten aggregation to dated landed traces and leave absent evidence visible.
#[test]
fn telemetry_scopes_live_reads_and_last_ten_landed_traces() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/landing_report_work_modes.json")).unwrap();
    let mut fixture = fixture;
    fixture["index"]["traces"][0]["train_pr"] = json!(10);
    fixture["landing"]["current-batch"]["train"]["pr"] = json!(10);
    fixture["landing"]["10"] = json!({"train":fixture["landing"]["current-batch"]["train"]});
    let unknown = json!({"kind":"writer","source":"owners.json","id":"not-recorded"});
    let absent = json!({"kind":"ci","source":"absent.json","id":"no-file"});
    fixture["index"]["traces"][0]["receipts"]
        .as_array_mut()
        .unwrap()
        .extend([unknown.clone(), absent.clone()]);
    let output = replay_live(&fixture, false);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let live: Value = serde_json::from_slice(&output.stdout).unwrap();
    let batch = live["traces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["batch_key"] == "current-batch")
        .unwrap();
    let missing = batch["missing_receipts"].as_array().unwrap();
    assert!(missing.contains(&unknown) && missing.contains(&absent));
    assert!(!batch["sources"].as_array().unwrap().contains(&unknown));
    let reasons = batch["missing_receipt_reasons"].as_array().unwrap();
    assert!(reasons.contains(&json!({"reference":absent,"reason":"source_missing"})));
    assert!(reasons.contains(&json!({"reference":unknown,"reason":"reference_not_found"})));
    fixture["receipt_issues"] = json!([
        {"reference":absent,"reason":"source_missing"},
        {"reference":unknown,"reason":"reference_not_found"}
    ]);
    assert_eq!(live, replay(&fixture));
    let rejected = replay_live(&fixture, true);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr)
        .contains("landing telemetry refused: keeper returned HTTP 403"));
    fixture["index"]["traces"][0]
        .as_object_mut()
        .unwrap()
        .remove("train_pr");
    fixture["landing"]["current-batch"]["train"]
        .as_object_mut()
        .unwrap()
        .remove("pr");
    check_last_ten(fixture);
}

/// Replay each captured source failure offline and refuse unknown reasons.
#[test]
fn telemetry_replays_captured_receipt_issues() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/landing_report_work_modes.json")).unwrap();
    let reference = json!({"kind":"ci","source":"absent.json","id":"no-file"});
    let mut fixture = fixture;
    fixture["index"]["traces"][1]["receipts"]
        .as_array_mut()
        .unwrap()
        .push(reference.clone());
    let batch = |report: Value| report["traces"][0]["missing_receipt_reasons"].clone();
    assert_eq!(
        batch(replay(&fixture)),
        json!([{"reference":reference,"reason":"reference_not_found"}])
    );
    for reason in [
        "source_missing",
        "source_unreadable",
        "source_too_large",
        "source_invalid_json",
        "source_contains_invalid_rows",
    ] {
        let issues = json!([{"reference":reference,"reason":reason}]);
        fixture["receipt_issues"] = issues.clone();
        assert_eq!(batch(replay(&fixture)), issues);
    }
    fixture["receipt_issues"][0]["reason"] = json!("unknown_reason");
    let rejected = run_fixture(&fixture);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("invalid landing telemetry JSON"));
}

/// Exercise the same ordering and coverage even without a fixture HTTP listener.
#[test]
fn telemetry_replays_last_ten_landed_traces_offline() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/landing_report_work_modes.json")).unwrap();
    check_last_ten(fixture);
}

/// Check dated landing order and null coverage using the offline entry point.
fn check_last_ten(mut fixture: Value) {
    fixture["receipts"] = json!([]);
    let trace = fixture["index"]["traces"][0].clone();
    let rows = fixture["landing"]["current-batch"].clone();
    for index in 10..22 {
        let key = format!("extra-{index}");
        let mut trace = trace.clone();
        trace["batch_key"] = json!(key);
        trace["receipts"] = json!([]);
        fixture["index"]["traces"]
            .as_array_mut()
            .unwrap()
            .push(trace);
        let mut rows = rows.clone();
        rows["train"]["batch_key"] = json!(key);
        rows["train"]["landed_at"] = json!(format!("2026-01-01T00:00:{index}Z"));
        let rows_merge = rows["train"]["merge"].clone();
        for record in ["stages", "jobs"] {
            for row in rows[record].as_array_mut().unwrap() {
                row["batch_key"] = json!(key);
                if row["head"] == rows_merge && row["ended_at_ms"].is_number() {
                    row["ended_at_ms"] = json!(5000 + index);
                }
            }
        }
        if index == 21 {
            rows["train"]["merge"] = Value::Null;
        }
        if index == 20 {
            rows["train"]["landed_at"] = Value::Null;
        }
        fixture["landing"][&key] = rows;
    }
    let result = replay(&fixture);
    assert_eq!(result["latest_landed_count"], 10);
    assert_eq!(result["traces"][0]["batch_key"], "extra-21");
    assert_eq!(result["latest_landed_slowest"], json!(["ci", 25145]));
    assert!(result["traces"][0]["alerts"].as_array().unwrap().is_empty());
    assert!(result["traces"][0]["work_mode"].is_null());
}

/// Refuse inconsistent scope while retaining incomplete authorized receipts.
#[test]
fn telemetry_refuses_identity_mismatch_and_uses_included_accepts() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/landing_report_work_modes.json")).unwrap();
    for (pointer, value, reason) in [
        (
            "/repo",
            json!("other/repo"),
            "repository or version mismatch",
        ),
        (
            "/attempts/rows/0/card_key",
            json!("demo:other"),
            "inconsistent writer attempt",
        ),
        (
            "/receipts/0/head",
            json!("c".repeat(40)),
            "writer receipt item or head mismatch",
        ),
        (
            "/index/traces/0/heads",
            json!([]),
            "invalid or duplicate landing trace identity",
        ),
        (
            "/index/traces/0/receipts/0/source",
            json!("../outside.json"),
            "landing receipt source is outside",
        ),
    ] {
        let mut changed = fixture.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        let output = run_fixture(&changed);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
    }
    let mut changed = fixture;
    let mut unresolved_owner = changed["receipts"][0].clone();
    unresolved_owner["id"] = json!("missing-usage");
    unresolved_owner["run_id"] = json!("missing-usage");
    changed["receipts"]
        .as_array_mut()
        .unwrap()
        .push(unresolved_owner);
    changed["index"]["traces"][0]["receipts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"source":"owners.json","id":"missing-usage","kind":"writer"}));
    let report = replay(&changed);
    let batch = report["traces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["batch_key"] == "current-batch")
        .unwrap();
    let attempts = batch["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 2);
    assert!(attempts
        .iter()
        .any(|row| row["usage_missing"] == "attempt_telemetry_unobserved"));
    assert!(attempts.iter().any(|row| row["usage"]["tokens_out"] == 18));
    changed["landing"]["current-batch"]["train"]["parts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"pr":999,"head":"f".repeat(40),"items":["demo:excluded"]}));
    for accepted in [Value::Null, json!(4800)] {
        changed["landing"]["current-batch"]["accepts"] = json!([2000, accepted]);
        let output = replay(&changed);
        let batch = output["traces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["batch_key"] == "current-batch")
            .unwrap();
        assert_eq!(batch["ready_at_ms"], 2000);
        assert_eq!(batch["ready_to_green_ms"], 3000);
    }
    changed["index"]["traces"][0]["train_pr"] = json!(9);
    changed["landing"]["9"] = json!({"train":{"repo":"example/repo","pr":8}});
    assert!(
        String::from_utf8_lossy(&run_fixture(&changed).stderr).contains("train identity mismatch")
    );
    changed["landing"]["current-batch"]["train"]["pr"] = json!(9);
    changed["landing"]["9"] = json!({"train":changed["landing"]["current-batch"]["train"]});
    let mut duplicate = changed["index"]["traces"][0].clone();
    duplicate.as_object_mut().unwrap().remove("batch_key");
    changed["index"]["traces"][0]
        .as_object_mut()
        .unwrap()
        .remove("train_pr");
    changed["index"]["traces"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert!(String::from_utf8_lossy(&run_fixture(&changed).stderr)
        .contains("duplicate resolved landing trace identity"));
}
