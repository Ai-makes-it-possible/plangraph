//! Prepare historical replay facts from the original checked-in CI exports.
use serde_json::{json, Value};
use std::path::Path;

/// Normalize only the fields present in the recorded workflow jobs.
pub(super) fn fixture() -> Value {
    let mut fixture: Value =
        serde_json::from_str(include_str!("../fixtures/landing_report_historical.json")).unwrap();
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/land/fixtures");
    let mut receipts = Vec::new();
    for trace in fixture["index"]["traces"].as_array_mut().unwrap() {
        let references = trace["receipts"].as_array().unwrap().clone();
        let batch = trace["batch_key"].as_str().unwrap().to_owned();
        for reference in references {
            let source =
                std::fs::read(directory.join(reference["source"].as_str().unwrap())).unwrap();
            let record: Value = serde_json::from_slice(&source).unwrap();
            assert_eq!(record["pr"], trace["train_pr"]);
            assert_eq!(record["run"].to_string(), reference["id"].as_str().unwrap());
            trace["heads"]
                .as_array_mut()
                .unwrap()
                .push(record["head"].clone());
            let jobs = record["jobs"].as_array().unwrap();
            let outcome = &jobs.iter().find(|job| job["name"] == "ci-gate").unwrap()["conclusion"];
            let jobs: Vec<_> = jobs.iter().map(|job| json!({
                "repo":"example/repo","batch_key":batch,"head":record["head"],"run_id":record["run"],
                "attempt":record["attempt"],"job_id":job["id"],"name":job["name"],
                "conclusion":job["conclusion"],"run_conclusion":outcome
            })).collect();
            receipts.push(json!({
                "kind":"ci","source":reference["source"],"id":reference["id"],"repo":"example/repo",
                "head":record["head"],"jobs":jobs
            }));
        }
    }
    fixture["receipts"] = json!(receipts);
    fixture
}

/// Pin the independent gate IDs and record unavailable historical timing explicitly.
pub(super) fn assert_replay(traces: &[Value]) {
    let gates = |pr| {
        traces.iter().find(|row| row["train_pr"] == pr).unwrap()["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|job| job["name"] == "ci-gate")
            .map(|job| {
                (
                    job["run_id"].as_u64().unwrap(),
                    job["job_id"].as_u64().unwrap(),
                    job["run_conclusion"].as_str().unwrap().to_owned(),
                )
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(
        gates(1303),
        [(45581988751, 139102516158, "success".into())].into()
    );
    assert_eq!(
        gates(1304),
        [
            (45588099867, 139122160967, "failure".into()),
            (45591011901, 139133614981, "success".into())
        ]
        .into()
    );
    for row in traces {
        for field in [
            "ready_at_ms",
            "main_green_at_ms",
            "ready_to_green_ms",
            "known_stage_ms",
            "work_mode",
        ] {
            assert!(row[field].is_null(), "{field}: {row}");
        }
        assert!(row["ci_critical_path"].as_array().unwrap().is_empty());
        assert!(row["alerts"].as_array().unwrap().is_empty());
        assert!(row["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|source| source["kind"] == "ci"));
        assert!(row["missing"]
            .as_array()
            .unwrap()
            .contains(&json!("stage_timing_unobserved")));
    }
}
