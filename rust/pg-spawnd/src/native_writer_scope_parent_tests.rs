//! Check nearest supervisor provenance through nested inert processes.
use crate::native_writer_scope_control::{activate, bind, Binding};
use serde_json::json;
use std::{path::Path, process::Command};

#[test]
fn the_launch_parent_is_bound_to_its_nearest_live_supervisor() {
    const ROOT: &str = "PG_SCOPE_PARENT_FIXTURE";
    let child = |state: &Path, level: &str| {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(ROOT, state)
            .env("PG_SCOPE_PARENT_LEVEL", level)
            .env(
                pg_worker_core::writer_publish::WRITER_RUN_ID,
                "run-grandparent",
            )
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
    };
    let record = |run: &str| json!({"run_id":run,"keeper_parent_principal":"fixture-parent"});
    if let Some(state) = std::env::var_os(ROOT) {
        let state = Path::new(&state);
        if std::env::var("PG_SCOPE_PARENT_LEVEL").unwrap() == "parent" {
            activate(state, &state.join("runs/run-parent/record.json")).unwrap();
            child(state, "child");
        } else {
            let mut child = record("run-child");
            child["keeper_parent_run_id"] = json!("run-forged");
            bind(state, &child).unwrap();
            let saved = Binding::load(state, "run-child").unwrap().unwrap();
            assert_eq!(saved.parent.as_deref(), Some("run-parent"));
        }
        return;
    }
    let state = tempfile::tempdir().unwrap();
    activate(
        state.path(),
        &state.path().join("runs/run-grandparent/record.json"),
    )
    .unwrap();
    child(state.path(), "parent");
}
