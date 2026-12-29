//! Check local parent provenance through an isolated child process.
use super::*;

/// The launch receipt trusts only a real ancestor and its recorded start time.
#[cfg(target_os = "linux")]
#[test]
fn the_launch_parent_is_bound_to_its_live_supervisor() {
    use pg_worker_core::run::{group_unix, record::run_dir};
    const ROOT: &str = "PG_SCOPE_PARENT_FIXTURE";
    if let Some(state) = std::env::var_os(ROOT) {
        let state = Path::new(&state);
        let mut child = json!({"keeper_parent_principal":"fixture-parent"});
        bind_launch_parent(state, &mut child);
        assert_eq!(child["keeper_parent_run_id"], "run-parent");
        let path = run_dir(state, "run-parent").unwrap().join("record.json");
        let mut parent = pg_spawnd::record_file::read_json(&path).unwrap();
        parent["supervisor_pid_start"] = json!(0);
        std::fs::write(path, parent.to_string()).unwrap();
        bind_launch_parent(state, &mut child);
        assert!(child["keeper_parent_run_id"].is_null());
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let directory = run_dir(state.path(), "run-parent").unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    let pid = std::process::id();
    let start = group_unix::proc_start_time(Path::new("/proc"), pid).unwrap();
    std::fs::write(directory.join("record.json"), json!({
        "run_id":"run-parent","run_kind":"native-codex","status":"running",
        "keeper_parent_principal":"fixture-parent","supervisor_pid":pid,"supervisor_pid_start":start
    }).to_string()).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env(ROOT, state.path())
        .env(pg_worker_core::writer_publish::WRITER_RUN_ID, "run-parent")
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}
