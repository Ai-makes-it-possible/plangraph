use super::*;
#[test]
fn error_flag_always_raises_no_progress_finding_even_for_routine_reasons() {
    let mut row =
        json!({"decision":"refused","reason":"ram","finding":"routine_refusal","error":true});
    raise_no_progress(&mut row);
    assert_eq!(row["finding"], "no_progress");
    assert_eq!(exit_code(&row), 2);
}

#[test]
fn routine_admission_refusals_are_healthy_unit_exits() {
    for reason in [
        "max_writers",
        "ram",
        "disk",
        "provider_quota",
        "kill_switch",
    ] {
        assert_eq!(exit_code(&json!({"decision":"refused","reason":reason})), 0);
    }
    assert_eq!(
        exit_code(&json!({"decision":"refused","reason":"keeper unavailable","error":true})),
        2
    );
}
#[test]
#[cfg(unix)]
fn lock_excludes_concurrent_ticks_then_reopens() {
    const CHILD: &str = "PG_FEEDER_LOCK_TEST_CHILD";
    const RAN: &str = "feeder lock checks ran";
    if std::env::var_os(CHILD).is_some() {
        let d = tempfile::tempdir().unwrap();
        let first = lock(d.path()).unwrap();
        assert!(lock(d.path()).is_err());
        drop(first);
        assert!(lock(d.path()).is_ok());
        println!("{RAN}");
        return;
    }
    // A child that another test forks while the lock file is open keeps its flock until it
    // execs, so the reacquire check runs alone in a fresh single-threaded process of this
    // test binary, where no other test can fork.
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "feeder::runtime::tests::lock_excludes_concurrent_ticks_then_reopens",
            "--test-threads=1",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && stdout.contains(RAN), "{stdout}");
}
#[test]
fn concurrent_events_remain_independent_json_lines() {
    let d = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        for writer in 0..8 {
            let path = d.path();
            scope.spawn(move|| {
            for n in 0..16 {append_event(path,&json!({"decision":"refused","writer":writer,"n":n,"reason":"x".repeat(2048)})).unwrap();}
        });
        }
    });
    let text = fs::read_to_string(d.path().join("events.jsonl")).unwrap();
    let rows: Vec<Value> = text
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(rows.len(), 128);
    let unique: std::collections::BTreeSet<_> = rows
        .iter()
        .map(|v| (v["writer"].as_u64().unwrap(), v["n"].as_u64().unwrap()))
        .collect();
    assert_eq!(unique.len(), 128);
}
#[test]
fn relative_repo_is_refused_before_any_read_or_claim() {
    let d = tempfile::tempdir().unwrap();
    let error = options(
        d.path(),
        &[
            "--once".into(),
            "--dry-run".into(),
            "--repo".into(),
            "relative".into(),
        ],
    )
    .unwrap_err();
    assert!(error.contains("absolute"));
}
