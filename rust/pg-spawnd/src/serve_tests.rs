#[cfg(target_os = "linux")]
#[test]
fn slot_bind_cfg_binds_only_with_reconcile_on_and_a_daemon_identity() {
    let state = tempfile::tempdir().unwrap();
    assert!(super::slot_bind_cfg(state.path(), false, None)
        .unwrap()
        .is_none());
    assert_eq!(
        super::slot_bind_cfg(state.path(), true, None).unwrap_err(),
        "slot bind: daemon start time unreadable"
    );
    let binding = super::daemon_slot_binding(state.path(), true)
        .unwrap()
        .unwrap();
    let pid = std::process::id();
    let started =
        pg_worker_core::run::group_unix::proc_start_time(std::path::Path::new("/proc"), pid)
            .unwrap();
    assert_eq!(binding.slots_dir, state.path());
    assert_eq!(
        (binding.daemon_pid, binding.daemon_start_time),
        (pid, started)
    );
}

#[cfg(unix)]
#[test]
fn transient_accept_errors_are_retryable() {
    for code in [23, 24] {
        assert!(super::retryable_accept(&std::io::Error::from_raw_os_error(
            code
        )));
    }
    for kind in [
        std::io::ErrorKind::Interrupted,
        std::io::ErrorKind::WouldBlock,
        std::io::ErrorKind::ConnectionAborted,
    ] {
        assert!(super::retryable_accept(&std::io::Error::from(kind)));
    }
    assert!(!super::retryable_accept(&std::io::Error::from(
        std::io::ErrorKind::PermissionDenied
    )));
}

/// Valid startup creates private state. Rejected socket paths still leave state alone.
#[cfg(target_os = "linux")]
#[test]
fn startup_checks_paths_before_creating_state() {
    const CHILD: &str = "PG_TEST_SERVE_STARTUP_PATHS";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("PG_URL", "fixture")
            .env("PLANGRAPH_RELIABILITY_RECONCILE", "on")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("private");
    pg_worker_core::run::record_io::create_private_dir(&root).unwrap();
    let state = root.join("state");
    let cfg = || super::SupervisorCfg::new(pg_worker_core::run::supervise::Config::default());
    let nested = state.join("spawnd.sock");
    assert_eq!(
        super::run(Some(nested.to_str().unwrap().into()), state.clone(), cfg()).unwrap_err(),
        "socket path would create the missing state directory"
    );
    assert!(!state.exists());

    let socket = root.join("spawnd.sock");
    std::fs::write(&socket, b"keep me").unwrap();
    assert_eq!(
        super::run(Some(socket.to_str().unwrap().into()), state.clone(), cfg()).unwrap_err(),
        "refusing non-socket file at socket path"
    );
    assert_eq!(std::fs::read(&socket).unwrap(), b"keep me");
    let link = root.join("link.sock");
    std::os::unix::fs::symlink(&socket, &link).unwrap();
    assert_eq!(
        super::run(Some(link.to_str().unwrap().into()), state.clone(), cfg()).unwrap_err(),
        "refusing non-socket file at socket path"
    );
    assert!(link.is_symlink());
    assert!(!state.exists());

    let (mut recovery, _, rss) = super::prepare_supervisor(&state, cfg()).unwrap();
    assert!(state.is_dir());
    assert!(recovery.owns_reconciliation());
    super::start_background(&state, &mut recovery, rss);
    let watcher = state.join("run-lifecycle/batch-claim-watch.lock");
    assert!(watcher.is_file());
    assert!(pg_worker_core::lockfile::try_lock(&watcher)
        .unwrap()
        .is_none());
    drop(recovery);

    // An invalid recovery inventory must leave even the socket parent absent.
    std::fs::write(state.join("runs"), b"broken").unwrap();
    let endpoint = root.join("endpoint");
    let socket = endpoint.join("spawnd.sock");
    assert_eq!(
        super::run(Some(socket.to_str().unwrap().into()), state, cfg()).unwrap_err(),
        crate::reconcile::ReconcileError::Invalid.to_string()
    );
    assert!(
        !endpoint.exists(),
        "refused startup created the socket parent"
    );
}

#[cfg(windows)]
#[test]
fn windows_serve_configuration_binds_with_reconciliation_enabled() {
    let state = tempfile::tempdir().unwrap();
    let binding = super::daemon_slot_binding(state.path(), true)
        .unwrap()
        .unwrap();
    assert_eq!(binding.slots_dir, state.path());
    assert_eq!(binding.daemon_pid, std::process::id());
    assert_ne!(binding.daemon_start_time, 0);
    assert!(super::daemon_slot_binding(state.path(), false)
        .unwrap()
        .is_none());
}

#[cfg(windows)]
#[test]
fn windows_run_binds_slots_when_reconcile_is_on() {
    let child = "PG_TEST_WINDOWS_SERVE_BINDING_CHILD";
    if std::env::var_os(child).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "serve::tests::windows_run_binds_slots_when_reconcile_is_on",
            ])
            .env(child, "1")
            .env("PLANGRAPH_RELIABILITY_RECONCILE", "on")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let cfg = super::SupervisorCfg::new(pg_worker_core::run::supervise::Config::default());
    let (guard, supervisor, _rss) = super::prepare_supervisor(state.path(), cfg).unwrap();
    assert!(guard.owns_reconciliation());
    let run = pg_worker_core::run::record::new_run_id();
    supervisor.claim_run(&run).unwrap();
    let claim = std::fs::read(state.path().join("runs").join(run).join("claim")).unwrap();
    let owner: serde_json::Value = serde_json::from_slice(&claim).unwrap();
    let pid = std::process::id();
    let started = pg_worker_core::run::group_windows::creation_time(pid).unwrap();
    assert_eq!(owner, serde_json::json!({"pid":pid,"start_time":started}));
}
/// Startup settles a reused PID before the first connection and preserves saved exits.
#[cfg(target_os = "linux")]
#[test]
fn startup_reconciles_reused_supervisor_pids_and_saved_exits() {
    use serde_json::{json, Value};
    let state = tempfile::tempdir().unwrap();
    let pid = std::process::id();
    let proc = std::path::Path::new("/proc");
    let start = pg_worker_core::run::group_unix::proc_start_time(proc, pid).unwrap();
    let fixtures = [
        ("run-a", start + 1, Value::Null, "failed"),
        ("run-b", start + 1, json!(0), "completed"),
        ("run-c", start + 1, json!(3), "failed"),
        ("run-d", start, Value::Null, "running"),
    ];
    for (id, start, code, _) in &fixtures {
        let dir = state.path().join("runs").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("record.json"),
            json!({"run_id":id,"status":"running",
            "supervisor_pid":pid,"supervisor_pid_start":start,"started":1.0,
            "exit_code":code,"stdout_tail":"VERDICT: PASS"})
            .to_string(),
        )
        .unwrap();
    }
    let cfg = super::SupervisorCfg::new(pg_worker_core::run::supervise::Config::default());
    let (mut recovery, _, _) = super::prepare_supervisor(state.path(), cfg).unwrap();
    recovery.start_watchers(state.path());
    for (id, _, code, status) in fixtures {
        let path = state.path().join("runs").join(id).join("record.json");
        let row = pg_spawnd::record_file::read_json(&path).unwrap();
        assert_eq!(row["status"], status, "{id}");
        assert_eq!(row["stdout_tail"], "VERDICT: PASS");
        if id == "run-a" {
            assert_eq!(row["reason"], "orphaned");
        } else {
            assert!(row["reason"].is_null());
            assert_eq!(row["exit_code"], code);
        }
    }
}
/// A call outside serve has no daemon RSS sample.
#[test]
fn spawnd_rss_health_is_instance_bound() {
    let request: super::CallToolRequestParams =
        serde_json::from_value(serde_json::json!({"name":"plangraph_agent_health"})).unwrap();
    let result = crate::tools::call_tool(&request, std::path::Path::new("unused")).unwrap();
    let payload: serde_json::Value =
        serde_json::from_str(&result.content[0].as_text().unwrap().text).unwrap();
    assert_eq!(payload.get("rss"), Some(&serde_json::Value::Null));
}
