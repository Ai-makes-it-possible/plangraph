use super::*;

fn launch(state: &Path, binding: &Path, run: &str) {
    fs::create_dir_all(state.join("launch")).unwrap();
    let doc = json!({"session_id": "s1", "run": run, "path": binding, "saved": b"placement"});
    fs::write(sidecar(state, "routing"), doc.to_string()).unwrap();
}

#[test]
fn a_confirmed_successor_saves_its_binding_and_another_session_saves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let binding = dir.path().join("bindings/run-hand");
    fs::create_dir_all(binding.parent().unwrap()).unwrap();
    launch(dir.path(), &binding, "run-a");
    commit(dir.path(), "routing", "other").unwrap();
    assert!(!binding.exists(), "a session that is not the launch's");
    commit(dir.path(), "routing", "s1").unwrap();
    assert_eq!(fs::read(&binding).unwrap(), b"placement");
    assert!(!sidecar(dir.path(), "routing").exists());
}

#[test]
fn a_stopped_attempt_ends_its_record_and_never_saves_its_binding() {
    let dir = tempfile::tempdir().unwrap();
    let binding = dir.path().join("bindings/run-hand");
    fs::create_dir_all(binding.parent().unwrap()).unwrap();
    launch(dir.path(), &binding, "run-a");
    let record = run_dir(dir.path(), "run-a").unwrap().join("record.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(
        &record,
        json!({"run_id": "run-a", "status": "running"}).to_string(),
    )
    .unwrap();
    settle(dir.path(), "routing", "s1");
    let row: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    assert_eq!(row["status"], "failed");
    assert_eq!(row["survivors"], json!([]));
    assert!(!binding.exists());
    assert!(!sidecar(dir.path(), "routing").exists());
}
