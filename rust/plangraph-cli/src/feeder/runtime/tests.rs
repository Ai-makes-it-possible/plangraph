use super::state::{append_event, exit_code, lock, raise_no_progress};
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
        gate: None,
        remote: None,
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
    // The tick lists the runs before it asks the Keeper.
    write_private_executable(
        dir.path().join("python3"),
        "#!/bin/sh\nprintf '{\"runs\":[]}'\n",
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
  snapshot*) printf '{"items":[{"key":"plangraph:NEXT","state":"claimed","epoch":1}]}\n200' ;;
  feeder_backoff*) printf '{"granted":true,"dispatch":true}\n200' ;;
  *) printf '{"items":[]}\n200' ;;
esac
"#,
        );
        // The tick reads fixture requirements from the checkout's origin/main.
        let git = |args: &[&str]| {
            assert!(std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.test",
                    "-c",
                    "commit.gpgSign=false",
                ])
                .args(args)
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success());
        };
        git(&["init", "-q"]);
        git(&["commit", "-qm", "trusted", "--allow-empty"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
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
            gate: None,
            remote: None,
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

/// Fixture-required tasks are removed before the batch picker can claim them.
#[test]
fn postgres_requirement_filters_before_feeder_claim() {
    const CHILD: &str = "PLANGRAPH_TEST_NO_WRITER_FIXTURE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "feeder::runtime::tests::postgres_requirement_filters_before_feeder_claim",
            ])
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }
    use crate::feeder::workflow::tick;
    use crate::feeder::{HostFacts, Policy};

    #[derive(Default)]
    struct Claims(Vec<String>);

    impl Launch for Claims {
        /// Record the candidates that reached the Keeper claim boundary.
        fn claim(&mut self, key: &str) -> Result<u64, ClaimError> {
            self.0.push(key.into());
            Err(ClaimError::Refused("fixture rejection".into()))
        }

        /// The test's Keeper adapter never grants a claim.
        fn release(&mut self, _: &str, _: u64) -> Result<(), String> {
            unreachable!()
        }

        /// The test's Keeper adapter never grants a claim.
        fn start(
            &mut self,
            _: &Value,
            _: &str,
            _: &std::collections::BTreeMap<String, u64>,
        ) -> Result<Value, String> {
            unreachable!()
        }
    }

    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .status()
            .unwrap()
            .success());
    };
    git(&["init", "-q"]);
    fs::create_dir_all(repo.path().join("docs/specs")).unwrap();
    fs::write(
        repo.path().join("docs/specs/REQUIRED.card.yaml"),
        r#"{"cards":{"REQUIRED":{"check_cmd":"test -n \"$PLANGRAPH_TEST_PG_DSN\""}}}"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("docs/specs/FREE.card.yaml"),
        "project: plangraph\ncards:\n  FREE:\n    check_cmd: |\n      echo '$PLANGRAPH_TEST_PG_DSN' # $PLANGRAPH_TEST_PG_DSN\n",
    )
    .unwrap();
    git(&["add", "docs"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.test",
        "commit",
        "-qm",
        "trusted",
    ]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let ready = json!({"items":[
        {"key":"plangraph:plangraph:REQUIRED","priority":9,"files":["src/a.rs"]},
        {"key":"plangraph:FREE","priority":8,"files":["src/b.rs"]}
    ]});
    let mut claims = Claims::default();
    let facts: HostFacts = serde_json::from_value(json!({"host":"coding","observed_at":100,"now":100,"free_ram_bytes":20000000000u64,"free_disk_bytes":20000000000u64,"quota_remaining_percent":100.0})).unwrap();
    let row = tick(
        &ready,
        &[],
        &facts,
        &Policy::default(),
        "",
        repo.path().to_str().unwrap(),
        "reviews",
        false,
        &mut claims,
    );
    assert_eq!(claims.0, ["plangraph:FREE"], "{row}");
    let mut refused = Claims::default();
    let missing = repo.path().join("missing");
    let refused_row = tick(
        &ready,
        &[],
        &facts,
        &Policy::default(),
        "",
        missing.to_str().unwrap(),
        "reviews",
        false,
        &mut refused,
    );
    assert!(refused.0.is_empty());
    assert!(refused_row["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["reason"]
            .as_str()
            .unwrap()
            .contains("trusted spec repository unavailable")));

    assert!(row["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["item_key"] == "plangraph:plangraph:REQUIRED"
            && item["reason"]
                .as_str()
                .unwrap()
                .contains("postgres_test_fixture_unavailable")));
}
