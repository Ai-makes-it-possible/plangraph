use super::*;

fn sample(rss: Option<u64>) -> Sample {
    Sample {
        instance: Some(Instance {
            pid: 11,
            start_ticks: 20,
            boot_id: "fixture".into(),
        }),
        source: Some("proc_status_vmrss".into()),
        rss_bytes: rss,
        cap_bytes: DEFAULT_CAP_BYTES,
        restart_enabled: true,
        observed_at: 30,
        serve_elapsed_seconds: 10,
        action: String::new(),
    }
}

#[test]
fn spawnd_rss_restart_defers_busy_or_replaced_daemon() {
    let state = tempfile::tempdir().unwrap();
    let watch = Watch::new(state.path(), DEFAULT_CAP_BYTES, true);
    for (rss, expected) in [
        (None, "unavailable"),
        (Some(DEFAULT_CAP_BYTES - 1), "within_cap"),
        (Some(DEFAULT_CAP_BYTES), "within_cap"),
    ] {
        let mut report = sample(rss);
        assert!(!watch.check_restart(
            &mut report,
            || panic!("idle check"),
            |_| panic!("manager check")
        ));
        assert_eq!(report.action, expected);
    }
    let mut report = sample(Some(DEFAULT_CAP_BYTES + 1));
    let admission = watch.enter().unwrap();
    assert!(!watch.check_restart(&mut report, || panic!("in-flight admission"), |_| true));
    assert_eq!(report.action, "busy");
    drop(admission);
    assert!(!watch.check_restart(&mut report, || false, |_| true));
    assert_eq!(report.action, "busy");
    assert!(!watch.check_restart(&mut report, || true, |_| false));
    assert_eq!(report.action, "restart_manager_unverified");
    assert!(!state.path().join(RESTART_FILE).exists());

    assert!(watch.check_restart(&mut report, || true, |id| id.pid == 11));
    assert!(watch.enter().is_none());
    let receipt: Sample =
        serde_json::from_slice(&std::fs::read(state.path().join(RESTART_FILE)).unwrap()).unwrap();
    assert_eq!(receipt.instance, report.instance);
    assert_eq!(receipt.action, "restart_requested");
}

#[test]
fn spawnd_rss_manager_requires_main_pid_and_restart_policy() {
    let show = "MainPID=11\nRestart=on-failure\nRestartPreventExitStatus=\nSuccessExitStatus=\n";
    assert!(manager_matches(show, 11));
    assert!(!manager_matches(show, 12));
    assert!(!manager_matches(&show.replace("on-failure", "no"), 11));
    assert!(!manager_matches(
        &show.replace("SuccessExitStatus=", "SuccessExitStatus=2"),
        11
    ));
}

#[test]
fn spawnd_rss_restart_is_host_opt_in() {
    let state = tempfile::tempdir().unwrap();
    let watch = Watch::new(state.path(), DEFAULT_CAP_BYTES, false);
    let mut report = sample(Some(DEFAULT_CAP_BYTES + 1));
    assert!(!watch.check_restart(&mut report, || panic!("idle check"), |_| true));
    assert_eq!(report.action, "restart_disabled");
    assert!(watch.enter().is_some());
}

#[test]
fn spawnd_rss_local_work_requires_a_terminal_record() {
    let state = tempfile::tempdir().unwrap();
    let run = state.path().join("runs/run-fixture");
    std::fs::create_dir_all(&run).unwrap();
    let record = run.join("record.json");
    for (row, idle) in [
        (
            r#"{"run_id":"run-fixture","status":"running","ended":null}"#,
            false,
        ),
        (
            r#"{"run_id":"run-fixture","status":"queued","ended":null}"#,
            false,
        ),
        (
            r#"{"run_id":"run-fixture","status":"completed","ended":null}"#,
            false,
        ),
        ("malformed", false),
        (
            r#"{"run_id":"run-replaced","status":"completed","ended":23}"#,
            false,
        ),
        (
            r#"{"run_id":"run-fixture","status":"completed","ended":23}"#,
            true,
        ),
    ] {
        std::fs::write(&record, row).unwrap();
        assert_eq!(crate::records::idle_for_restart(state.path()), idle);
    }
}
