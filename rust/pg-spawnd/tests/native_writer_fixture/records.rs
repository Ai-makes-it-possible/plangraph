//! Check the saved run records of the end-to-end fixture after its launches.
use std::{fs, io::ErrorKind, path::Path};

/// Three reviews cite the same HIGH file without fewer blockers: the churn rule names the stop.
pub fn verify_reject_stop(state: &Path) {
    let mut rejected = Vec::new();
    for entry in fs::read_dir(state.join("runs")).unwrap() {
        let path = entry.unwrap().path().join("record.json");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => panic!("{}: {error}", path.display()),
        };
        let record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let brief = record["manifest"]["brief"].as_str();
        if brief.is_some_and(|brief| brief.starts_with("brief marker reject marker")) {
            rejected.push(record);
        }
    }
    assert_eq!(rejected.len(), 1, "one rejected fixture run: {rejected:?}");
    let record = &rejected[0];
    assert_eq!(record["round_stop"], "high_file_churn", "{record}");
    assert_eq!(record["review_rounds"], 3, "{record}");
}

/// Check the first ledger row of each completed run and compare their changed line counts.
pub fn verify_completed_rows(state: &Path, expected: &[u64]) {
    let mut completed = Vec::new();
    for entry in fs::read_dir(state.join("runs")).unwrap() {
        let path = entry.unwrap().path().join("ledger.jsonl");
        if !path.exists() {
            continue;
        }
        let ledger = fs::read_to_string(path).unwrap();
        let row: serde_json::Value = serde_json::from_str(ledger.lines().next().unwrap()).unwrap();
        if row["exit_code"] == 0 {
            // One counted CLI execution per completed run logs 1,234.
            assert_eq!(row["tokens"], 1234);
            assert_eq!(row["review_rounds"], 1);
            assert!(row["wall_minutes"].as_f64().unwrap() > 0.0);
            completed.push(row["changed_lines"].as_u64().unwrap());
        }
    }
    completed.sort_unstable();
    assert_eq!(completed, expected);
}
