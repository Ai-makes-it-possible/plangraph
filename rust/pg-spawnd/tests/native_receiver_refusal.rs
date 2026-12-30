//! Detached native startup rejects a queued admission before assigning drives or a writer.
#![cfg(target_os = "linux")]

use serde_json::{json, Value};
use std::{fs, process::Command};

/// Exercise the native-writer entry point with a busy CPU sample and private launch records.
#[test]
fn native_receiver_proves_only_its_unreserved_capacity_refusal() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let proc = root.join("proc");
    fs::create_dir_all(proc.join("pressure")).unwrap();
    fs::write(proc.join("pressure/cpu"), "some avg60=20.00 total=1\n").unwrap();
    for case in ["owned", "wrongrun", "cancelled", "reserved"] {
        let id = format!("run-{case}");
        let dir = root.join("runs").join(&id);
        fs::create_dir_all(&dir).unwrap();
        let record_path = dir.join("record.json");
        let request_path = dir.join("native-request.json");
        let record = json!({"run_id":id, "role":"implement", "run_kind":"native-codex",
            "status":"running", "started":1.0, "host":"fixture", "repo":root,
            "item_key":"demo:ONE", "item_keys":["demo:ONE"]});
        let mut saved = record.clone();
        match case {
            "wrongrun" => saved["run_id"] = json!("run-other"),
            "cancelled" => {
                saved["status"] = json!("cancelled");
                saved["ended"] = json!(2.0);
            }
            "reserved" => saved["cargo_build"] = json!({"primary":"fixture-target"}),
            _ => (),
        }
        fs::write(&record_path, saved.to_string()).unwrap();
        let card = json!({"lane_admitted":true, "item_keys":["demo:ONE"],
            "claim_epochs":{"demo:ONE":17}, "writer_status_path":root.join("status.txt")});
        fs::write(
            &request_path,
            json!({"record":record, "record_path":record_path,
            "card":card, "prompt":"fixture"})
            .to_string(),
        )
        .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .env_clear()
            .env("HOME", &root)
            .env("PATH", "/usr/bin:/bin")
            .env("PLANGRAPH_PROC_ROOT", &proc)
            .args(["native-writer", request_path.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{case}: {output:?}");
        let row: Value = serde_json::from_slice(&fs::read(&record_path).unwrap()).unwrap();
        if case == "owned" {
            assert_eq!(row["status"], "refused", "{row}");
            assert_eq!(
                row["reason"].as_str().unwrap().split(':').next(),
                Some("cpu_short")
            );
            assert_eq!(row["receiver_capacity_refused"], json!({"demo:ONE":17}));
            assert_eq!(row["writer_status_path"], card["writer_status_path"]);
            assert!(
                row["ended"].is_number() && row["cargo_build"].is_null() && row["pid"].is_null()
            );
        } else {
            assert_eq!(row, saved, "{case}");
        }
        assert!(!dir.join("worktree").exists());
    }
}
