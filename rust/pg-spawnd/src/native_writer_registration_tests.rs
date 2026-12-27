use super::*;

/// The launch request and initial run agree on the admitted identity and complete roster.
#[test]
fn launch_request_uses_the_admitted_run_and_roster() {
    let state = tempfile::tempdir().unwrap();
    for card in [
        json!({"admission_run_id":"run-claimed", "item_keys":["demo:ONE", "demo:TWO"]}),
        json!({"item_keys":["demo:LEGACY"]}),
    ] {
        let run = card["admission_run_id"].as_str().unwrap_or("run-legacy");
        let directory = run_dir(state.path(), run).unwrap();
        let input = json!({"prompt":"work", "cargo_build":{"target":"fixture"}});
        let seed = json!({"run_id":run, "item_keys":["demo:OLD"], "status":"running"});
        let record = save_launch(state.path(), &directory, &input, &card, seed).unwrap();
        assert_eq!(record["run_id"], run);
        assert_eq!(record["item_keys"], card["item_keys"]);
        let path = directory.join("record.json");
        assert_eq!(read_json(&path).unwrap(), record);
        let saved = read_json(&directory.join("native-request.json")).unwrap();
        assert_eq!(saved["record"], record);
        assert_eq!(saved["record_path"], json!(path));
        assert_eq!(saved["card"], card);
        for key in ["prompt", "cargo_build"] {
            assert_eq!(saved[key], input[key]);
        }
    }
}
/// The public record keeps the supervisor's identity fields while masking planted credentials.
#[test]
fn registration_keeps_structural_fields_and_masks_secrets() {
    let state = tempfile::tempdir().unwrap();
    let directory = run_dir(state.path(), "run-fixture").unwrap();
    let reference = "refs/heads/codex/batch-spawner-admission-2";
    let path = "/tmp/example/source/checkouts/native/writer/registration/fixture";
    let token = "fixture-value";
    let seed = json!({"run_id":"run-fixture","status":"running","base_ref":reference,
        "branch":reference,"repo":path,"tool_path":format!("{path}/bin:/usr/bin"),
        "PATH":format!("{path}/bin:/usr/bin"),"tree_sha":"7".repeat(40),"head":"8".repeat(40),
        "cwd":path,"nested":{"api_token":token}});
    let card = json!({"item_keys":["demo:ONE"]});
    let record = save_launch(
        state.path(),
        &directory,
        &json!({"prompt":"work"}),
        &card,
        seed.clone(),
    )
    .unwrap();
    for field in [
        "base_ref",
        "branch",
        "repo",
        "tool_path",
        "PATH",
        "tree_sha",
        "head",
        "cwd",
    ] {
        assert_eq!(record[field], seed[field], "{field}");
    }
    assert!(!record.to_string().contains(token));
    assert_eq!(record["nested"]["api_token"], "[REDACTED]");
    assert_eq!(read_json(&directory.join("record.json")).unwrap(), record);
}
