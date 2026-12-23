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
    write_private_executable(dir.path().join("curl"), "#!/bin/sh\n/bin/sleep 8\nexit 1\n");
    let env = Env::from([
        ("PG_URL".into(), "http://fixture.invalid".into()),
        ("PG_TOKEN_FILE".into(), token.to_string_lossy().into_owned()),
        ("PATH".into(), dir.path().to_string_lossy().into_owned()),
    ]);
    let decide = |budget| {
        fs::write(&options.policy, format!("tick_budget_seconds = {budget}\n")).unwrap();
        decision(dir.path(), &env, &options, dir.path()).unwrap_err()
    };
    for invalid in [0, TICK_LAUNCH_SECS, TICK_LAUNCH_SECS + 1] {
        assert_eq!(decide(invalid), "invalid tick_budget_seconds");
    }
    let start = Instant::now();
    options.started = Some(start);
    fs::write(&options.policy, "tick_budget_seconds = 1\n").unwrap();
    assert_eq!(
        decision(dir.path(), &env, &options, dir.path()).unwrap_err(),
        DEADLINE
    );
    assert!(start.elapsed() >= Duration::from_secs(1) && start.elapsed() < Duration::from_secs(7));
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

/// A claim the Keeper refuses for its spec is a refusal of that item alone: the tick goes on to
/// the next lane. An answer that says nothing about the item ends it.
#[cfg(unix)]
#[test]
fn a_claim_refused_for_its_spec_leaves_the_next_lane_to_start() {
    use pg_worker_core::executable_test_support::write_private_executable;

    for (status, code, goes_on) in [
        (409, "needs_spec", true),
        (409, "unknown", true),
        (503, "unavailable", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let script = |name: &str, body: &str| {
            write_private_executable(at(name), format!("#!/bin/sh\n{body}"));
        };
        script(
            "curl",
            r#"previous= data= verb=
for arg do
  if [ "$previous" = --data ]; then data=$arg; fi
  case "$arg" in http://fixture.invalid/v1/*) verb=${arg##*/} ;; esac
  previous=$arg
done
case "$verb:$data" in
  claim*NOSPEC*) printf '{"error":"%s","msg":"no packet on main"}\n%s' "$CODE" "$STATUS" ;;
  claim*) printf '{"epoch":1}\n200' ;;
  *) printf '{"items":[]}\n200' ;;
esac
"#,
        );
        script(
            "python3",
            r#"printf '{"status":"running","run_id":"fixture-run"}'
"#,
        );
        fs::write(at("token"), "fixture-token").unwrap();
        let env = Env::from([
            ("PATH".into(), dir.path().display().to_string()),
            ("CODE".into(), code.into()),
            ("STATUS".into(), status.to_string()),
            ("PG_URL".into(), "http://fixture.invalid".into()),
            ("PG_TOKEN_FILE".into(), at("token").display().to_string()),
        ]);
        let mut adapter = Adapters {
            keeper: Keeper { env: &env },
            env: &env,
            repo: dir.path().into(),
            state: dir.path().into(),
            host: "fixture-host".into(),
        };
        let facts: HostFacts = serde_json::from_value(json!({
            "host":"fixture-host","free_ram_bytes":12000000000u64,"free_disk_bytes":20000000000u64,
            "quota_remaining_percent":80,"observed_at":1000,"now":1000
        }))
        .unwrap();
        let items = json!({"items":[
            {"key":"plangraph:NOSPEC","state":"open","priority":9,"files":["src/a.rs"]},
            {"key":"plangraph:NEXT","state":"open","priority":1,"files":["src/b.rs"]}]});
        let repo = dir.path().to_string_lossy();
        let policy = Policy {
            max_writers: [("fixture-host".to_owned(), 1)].into(),
            ..Policy::default()
        };
        let row = tick(
            &items,
            &[],
            &facts,
            &policy,
            "rules",
            &repo,
            &repo,
            false,
            &mut adapter,
        );
        if goes_on {
            assert_eq!(row["decision"], "spawned", "{code}: {row}");
            assert_eq!(row["item_key"], "plangraph:NEXT", "{code}: {row}");
            let reason = format!("{code}: no packet on main");
            assert_eq!(
                row["skipped"],
                json!([{"item_key":"plangraph:NOSPEC", "reason":reason}]),
                "{row}"
            );
        } else {
            assert_eq!(row["decision"], "refused", "{row}");
            assert_eq!(row["error"], true, "{row}");
        }
    }
}
