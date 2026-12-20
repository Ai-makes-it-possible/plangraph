use super::*;

/// Use one floor for defaults, cap validation, and diagnostics.
#[test]
fn spawnd_rss_cap_error_reports_the_default_floor() {
    let floor = DEFAULT_CAP_BYTES.to_string();
    let below = (DEFAULT_CAP_BYTES - 1).to_string();
    assert_eq!(parse_cap(None), Ok(DEFAULT_CAP_BYTES));
    assert_eq!(parse_cap(Some(OsStr::new(&floor))), Ok(DEFAULT_CAP_BYTES));
    assert_eq!(
        parse_cap(Some(OsStr::new(&below))),
        Err(format!(
            "PG_SPAWND_RSS_CAP_BYTES must be at least {DEFAULT_CAP_BYTES}"
        ))
    );
}

/// Construct a sample with a known instance and cap for restart tests.
pub(crate) fn sample(rss: Option<u64>) -> Sample {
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

/// Keep the sample and its strict over-cap indicator together in the tool response.
#[test]
fn spawnd_rss_health_reports_sample_and_cap_crossing() {
    let state = tempfile::tempdir().unwrap();
    for (bytes, over_cap) in [(DEFAULT_CAP_BYTES, false), (DEFAULT_CAP_BYTES + 1, true)] {
        let report = sample(Some(bytes));
        let health = health(state.path(), None, Some(&report));
        let payload: serde_json::Value =
            serde_json::from_str(&health.content[0].as_text().unwrap().text).unwrap();
        assert_eq!(payload["rss"], serde_json::to_value(&report).unwrap());
        assert_eq!(payload["rss_over_cap"], over_cap);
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

/// Observe RSS immediately, but leave state creation to the owner.
#[test]
fn spawnd_rss_missing_state_keeps_samples_in_memory_until_state_exists() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("absent");
    let supervisor = Supervisor::new(pg_worker_core::run::supervisor::SupervisorCfg::new(
        Default::default(),
    ))
    .unwrap();
    let watch = Watch::new(&state, DEFAULT_CAP_BYTES, false);
    assert!(!watch.tick(&supervisor));
    assert!(watch.sample().is_some());
    assert!(!state.exists(), "an RSS tick created the state directory");

    std::fs::create_dir(&state).unwrap();
    assert!(!watch.tick(&supervisor));
    let recorded: Sample =
        serde_json::from_slice(&std::fs::read(state.join(SAMPLE_FILE)).unwrap()).unwrap();
    assert_eq!(recorded.cap_bytes, DEFAULT_CAP_BYTES);
}

/// An absent state directory cannot hold the receipt required for restart.
#[test]
fn spawnd_rss_missing_state_refuses_restart_without_creating_state() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("absent");
    let watch = Watch::new(&state, DEFAULT_CAP_BYTES, true);
    let mut report = sample(Some(DEFAULT_CAP_BYTES + 1));

    assert!(!watch.check_restart(&mut report, || true, |_| true));
    assert_eq!(report.action, "restart_receipt_failed");
    assert!(watch.enter().is_some());
    assert!(!state.exists());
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
