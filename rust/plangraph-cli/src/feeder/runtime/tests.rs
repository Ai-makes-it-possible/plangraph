use super::*;

/// Claim and snapshot transports stop even if curl ignores its own timeout.
#[cfg(unix)]
#[test]
fn batch_keeper_calls_have_a_command_deadline_and_bounded_curl_timeout() {
    use super::super::deadline::DEADLINE;
    use pg_worker_core::executable_test_support::write_private_executable;

    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token");
    fs::write(&token, "fixture-token").unwrap();
    write_private_executable(
        dir.path().join("curl"),
        r#"#!/bin/sh
previous=
for arg do
    if [ "$previous" = --max-time ]; then printf '%s\n' "$arg" > "$FIXTURE/timeout"; fi
    previous=$arg
done
/bin/sleep 8
printf '{"epoch":1,"items":[]}\n200'
"#,
    );
    let env = Env::from([
        ("PG_URL".into(), "http://fixture.invalid".into()),
        ("PG_TOKEN_FILE".into(), token.to_string_lossy().into_owned()),
        ("PATH".into(), dir.path().to_string_lossy().into_owned()),
        ("FIXTURE".into(), dir.path().to_string_lossy().into_owned()),
    ]);
    let mut adapter = Adapters {
        keeper: Keeper { env: &env },
        env: &env,
        repo: dir.path().into(),
        state: dir.path().into(),
        host: "fixture".into(),
    };
    for claim in [true, false] {
        let start = Instant::now();
        let hard = start + Duration::from_secs(2);
        let _deadline = Deadlines {
            work: hard,
            launch: hard,
            hard,
        }
        .install();
        let error = if claim {
            match adapter.claim("plangraph:FIXTURE").unwrap_err() {
                ClaimError::Unavailable(error) => error,
                other => panic!("unexpected claim error: {other:?}"),
            }
        } else {
            adapter
                .rival("plangraph:FIXTURE", &["src/lib.rs".into()], &[])
                .unwrap_err()
        };
        assert_eq!(error, DEADLINE);
        assert_eq!(
            fs::read_to_string(dir.path().join("timeout")).unwrap(),
            "2\n"
        );
        assert!(Instant::now() >= hard && start.elapsed() < Duration::from_secs(7));
    }
}

/// Runtime policy bounds a real Keeper subprocess and rejects budgets outside its range.
#[cfg(unix)]
#[test]
fn configured_work_budget_bounds_ready_and_validates_the_range() {
    use super::super::deadline::DEADLINE;
    use pg_worker_core::executable_test_support::write_private_executable;

    let dir = tempfile::tempdir().unwrap();
    let mut options = options(dir.path(), &["--once".into(), "--dry-run".into()]).unwrap();
    options.repo = dir.path().into();
    options.policy = dir.path().join("policy.toml");
    let token = dir.path().join("token");
    fs::write(&token, "fixture-token").unwrap();
    // A cold tick's first request stays pending longer than its work deadline.
    // The child ignores curl's own limit so this also checks the parent process bound.
    write_private_executable(
        dir.path().join("curl"),
        r#"#!/bin/sh
previous=
for arg do
    if [ "$previous" = --max-time ]; then printf 'max-time=%s\n' "$arg" >> "$FIXTURE/requests"; fi
    case "$arg" in http://fixture.invalid/v1/*) printf '%s\n' "${arg##*/}" >> "$FIXTURE/requests" ;; esac
    previous=$arg
done
/bin/sleep 8
exit 1
"#,
    );
    let env = Env::from([
        ("PG_URL".into(), "http://fixture.invalid".into()),
        ("PG_TOKEN_FILE".into(), token.to_string_lossy().into_owned()),
        ("PATH".into(), dir.path().to_string_lossy().into_owned()),
        ("FIXTURE".into(), dir.path().to_string_lossy().into_owned()),
    ]);
    let decide = |budget| {
        fs::write(&options.policy, format!("tick_budget_seconds = {budget}\n")).unwrap();
        decision(dir.path(), &env, &options, dir.path()).unwrap_err()
    };
    for invalid in [0, TICK_LAUNCH_SECS, TICK_LAUNCH_SECS + 1] {
        assert_eq!(decide(invalid), "invalid tick_budget_seconds");
    }
    fs::write(&options.policy, "tick_budget_seconds = 1\n").unwrap();
    let start = Instant::now();
    options.started = Some(start);
    let result = decision(dir.path(), &env, &options, dir.path()).unwrap_err();
    let elapsed = start.elapsed();
    let requests = fs::read_to_string(dir.path().join("requests")).unwrap();
    assert_eq!(
        result, DEADLINE,
        "after {elapsed:?}, requests: {requests:?}"
    );
    assert!(elapsed >= Duration::from_secs(1) && elapsed < Duration::from_secs(7));
    assert_eq!(
        requests,
        "max-time=1\nready?fmt=json&all=1&agent=1&project=plangraph\n"
    );
}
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
