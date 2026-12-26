#[test]
fn readback_discovery_expires_instead_of_using_optional_fallbacks() {
    use pg_worker_core::executable_test_support::write_private_executable;

    for stage in ["roster", "windows", "mount", "quota"] {
        let mut live = Live::new("dell", "[max_writers]\ndell = 5\n");
        let home = live.dir.path();
        let script = |name, body: &str| {
            write_private_executable(
                home.join("bin").join(name),
                format!("#!/bin/sh\ncd \"{}\" || exit 1\n{body}", home.display()),
            );
        };
        let slow = "printf started > probe-started; exec /bin/sleep 60";
        let parsed = options(
            home,
            &["--once".into(), "--live-facts".into(), "--readback".into()],
        )
        .unwrap();
        live.options.dry = parsed.dry;
        live.options.readback = parsed.readback;
        live.options.local_quota = super::super::super::adapters::quota_snapshots;
        fs::write(home.join("token"), "fixture-token").unwrap();
        live.env.insert(
            "PG_TOKEN_FILE".into(),
            home.join("token").display().to_string(),
        );
        live.env
            .insert("PG_URL".into(), "http://fixture.invalid".into());
        script(
            "curl",
            r#"for arg do
  case "$arg" in 'http://fixture.invalid/v1/ready?fmt=json&all=1&agent=1&project=plangraph')
printf started > ready-started; printf '{"items":[]}\n200'; exit 0 ;;
  'http://fixture.invalid/v1/snapshot?fmt=json&max_age=60')
printf '{"items":[]}\n200'; exit 0 ;;
  esac
done
printf unexpected > forbidden; exit 1"#,
        );
        let quota = if stage == "quota" {
            slow
        } else {
            "printf unexpected > forbidden; exit 1"
        };
        script(
            "python3",
            &format!(
                "case \"$1:$2:$3\" in
-m:plangraph.spawner.cli:ps) printf '{{\"runs\":[]}}' ;;
-c:*) {quota} ;;
*) printf unexpected > forbidden; exit 1 ;;
esac"
            ),
        );
        match stage {
            "roster" => {
                let sessions = super::super::super::lanes::sessions_dir(home, &live.env);
                fs::create_dir_all(&sessions).unwrap();
                fs::write(sessions.join("fixture.json"), r#"{"name":"writer","session_name":"fixture","session_id":"fixture","host":"dell"}"#).unwrap();
                script("claude", slow);
            }
            "windows" => {
                live.env.insert("WSL_INTEROP".into(), "fixture".into());
                script("powershell.exe", slow);
            }
            "mount" => {
                live.env.insert(
                    pg_worker_core::work_disks::WORKTREE_MOUNTS.into(),
                    home.canonicalize().unwrap().display().to_string(),
                );
                script("mountpoint", slow);
            }
            "quota" => {}
            _ => unreachable!(),
        }
        let state = home.join("feeder-state");
        let cache = state.join("windows-free-ram.json");
        if stage == "windows" {
            live.options.disk_usage = |path| {
                assert_eq!(path.file_name().unwrap(), "feeder-state");
                assert!(path.join("windows-free-ram.json").is_file());
                Ok(20_000_000_000)
            };
            fs::create_dir(&state).unwrap();
            fs::write(
                &cache,
                json!({"at":TICK,"free_bytes":19000000000u64}).to_string(),
            )
            .unwrap();
        }
        let before = fs::read(&cache).ok();
        {
            let now = Instant::now();
            let _guard = Deadlines {
                work: now + Duration::from_secs(5),
                launch: now,
                hard: now + Duration::from_secs(5),
            }
            .install();
            assert_eq!(
                decision(home, &live.env, &live.options, &state).unwrap_err(),
                "tick_deadline",
                "{stage}"
            );
        }
        assert!(home.join("probe-started").exists(), "{stage}");
        assert!(!home.join("forbidden").exists(), "{stage}");
        assert_eq!(fs::read(&cache).ok(), before, "{stage}");
        fs::remove_file(home.join("probe-started")).unwrap();
        // The writers' session roster is read before the Keeper is asked.
        assert_eq!(home.join("ready-started").exists(), stage != "roster");
        let _ = fs::remove_file(home.join("ready-started"));
        let expired = Instant::now();
        let _guard = Deadlines {
            work: expired,
            launch: expired,
            hard: expired,
        }
        .install();
        assert_eq!(
            decision(home, &live.env, &live.options, &state).unwrap_err(),
            "tick_deadline",
            "{stage}"
        );
        assert!(
            !home.join("ready-started").exists() && !home.join("probe-started").exists(),
            "{stage}"
        );
    }
}

#[test]
fn readback_ignores_the_kill_switch_and_checks_the_principal() {
    struct Principal(&'static str);
    impl Transport for Principal {
        fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
            assert!(body.is_none(), "readback writes nothing: {verb}");
            match verb {
                "attempts?fmt=json&since=7d" => Ok(json!([])),
                "feeder_backoff?fmt=json&project=plangraph" => {
                    Ok(json!({"limits":{},"items":{}}))
                }
                "whoami?fmt=json" => Ok(json!({"name":"fixture","role":self.0})),
                _ => panic!("unexpected Keeper verb: {verb}"),
            }
        }
    }
    let mut live = Live::new("dell", "[max_writers]\ndell = 5\n");
    live.options.readback = true;
    let config = live.dir.path().join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("feeder.off"), "").unwrap();
    let decide = |role| {
        live.decision_with_keeper(&[], Some(&Principal(role)))
            .unwrap()
    };
    let worker = decide("worker");
    assert_eq!(worker["decision"], "would_spawn");
    assert_eq!(worker["kill_switch_ignored"], true);
    assert_eq!(
        decide("router")["refusals"],
        json!(["keeper_principal:fixture:router"])
    );
}

/// A pacing snapshot still counts ready reviews after the work cutoff.
#[test]
fn pacing_snapshot_uses_the_hard_deadline() {
    use crate::feeder::deadline::{DeadlineGuard, DEADLINE};
    use std::cell::RefCell;

    struct PacingKeeper {
        hard: Instant,
        guard: RefCell<Option<DeadlineGuard>>,
    }
    impl Transport for PacingKeeper {
        fn call(&self, verb: &str, _: Option<Value>) -> Result<Value, String> {
            if verb == "snapshot?fmt=json&max_age=60" {
                return Err(DEADLINE.into());
            }
            if verb == "attempts?fmt=json&since=7d" {
                return Ok(json!([]));
            }
            // The start budget is the last read before admission.
            assert_eq!(verb, "feeder_backoff?fmt=json&project=plangraph");
            let work = Instant::now();
            *self.guard.borrow_mut() = Some(
                Deadlines {
                    work,
                    launch: self.hard,
                    hard: self.hard,
                }
                .install(),
            );
            Ok(json!({"limits":{},"items":{}}))
        }
        fn call_before(
            &self,
            verb: &str,
            _: Option<Value>,
            end: Option<Instant>,
        ) -> Result<Value, String> {
            assert_eq!(verb, "snapshot?fmt=json&max_age=60");
            assert_eq!(end, Some(self.hard));
            Ok(json!({"items":[{"key":"plangraph:REVIEW","state":"in_review"}]}))
        }
    }
    let mut live = Live::new("fixture-worker", "[max_writers]\nfixture-worker = 5\n");
    live.options.dry = false;
    let keeper = PacingKeeper {
        hard: Instant::now() + Duration::from_secs(60),
        guard: RefCell::new(None),
    };
    let row = live.decision_with_keeper(&[], Some(&keeper)).unwrap();
    assert_eq!(row["reason"], "tick_budget", "{row}");
    assert_eq!(row["codex_pool"]["ready_items"], 2, "{row}");
}

