//! Live-facts decisions: the RAM budget, PSI pacing and unknown-host refusal.
use super::*;

fn live_facts(host: &str, running: usize, free_ram: u64) -> HostFacts {
    serde_json::from_value(json!({
        "host":host, "free_ram_bytes":free_ram,
        "free_disk_bytes":20000000000u64, "quota_remaining_percent":80,
        "observed_at":1000, "now":1000, "running_writers":running
    }))
    .unwrap()
}
fn cpu(cpus: usize, load1: Option<f64>, psi: bool) -> capacity::Cpu {
    capacity::Cpu { cpus, load1, psi }
}
#[test]
fn live_slots_follow_free_ram_above_the_floor_not_load() {
    let mut policy = Policy::default();
    policy.max_writers.insert("fixture-worker".into(), 7);
    // 7 GB free - 3 GB floor = 4 GB = one 4 GB writer on top of the 5 running.
    let mut facts = live_facts("fixture-worker", 5, 7_000_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(12, Some(0.5), false),
        capacity::Limits::default(),
    )
    .unwrap();
    assert_eq!((b.slots_by_ram, b.limit, b.load_paced), (1, Some(6), false));
    assert_eq!(facts.free_ram_bytes, 4_000_000_000);
    assert_eq!(admit(&facts, &policy), Admission::Admit);
    facts.running_writers = 6;
    assert_eq!(
        admit(&facts, &policy),
        Admission::Refuse("max_writers".into())
    );
    // Load 11.5 on 12 cpus changes nothing: only RAM sets the slots.
    let mut facts = live_facts("fixture-worker", 5, 7_000_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(12, Some(11.5), false),
        capacity::Limits::default(),
    )
    .unwrap();
    assert_eq!(b.limit, Some(6));
    assert_eq!(admit(&facts, &policy), Admission::Admit);
}
#[test]
fn without_a_psi_file_load_falls_back_to_one_new_writer_per_tick_and_says_so() {
    // The workstation of 2026-11-24: 32 cpus, load1 ~100, 86 GB free, no writer.
    let mut policy = Policy::default();
    policy.max_writers.insert("workstation".into(), 8);
    let mut facts = live_facts("workstation", 0, 86_000_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(32, Some(100.0), false),
        capacity::Limits::default(),
    )
    .unwrap();
    assert_eq!(b.slots_by_ram, 20);
    assert_eq!(
        (b.new_writers_allowed, b.load_paced, b.limit),
        (1, true, Some(1))
    );
    assert_eq!(admit(&facts, &policy), Admission::Admit);
    facts.running_writers = 1;
    assert_eq!(
        admit(&facts, &policy),
        Admission::Refuse("max_writers".into())
    );
    // With a PSI file the same load does not pace.
    policy.max_writers.insert("workstation".into(), 8);
    let mut facts = live_facts("workstation", 0, 86_000_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(32, Some(100.0), true),
        capacity::Limits::default(),
    )
    .unwrap();
    assert_eq!((b.new_writers_allowed, b.load_paced), (8, false));
}
#[test]
fn a_host_the_policy_does_not_list_refuses_by_name_even_with_free_ram() {
    let mut policy = Policy::default();
    let mut facts = live_facts("mystery", 0, 86_000_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(32, Some(1.0), false),
        capacity::Limits {
            writer_ceiling: Some(9),
            ..capacity::Limits::default()
        },
    )
    .unwrap();
    assert_eq!(
        (b.slots_by_ram, b.new_writers_allowed, b.limit),
        (20, 0, None)
    );
    assert!(!policy.max_writers.contains_key("mystery"));
    assert_eq!(
        admit(&facts, &policy),
        Admission::Refuse("unknown_host:mystery".into())
    );
}

#[test]
fn no_free_ram_above_the_floor_gives_no_slot_whatever_the_load() {
    let mut policy = Policy::default();
    let mut facts = live_facts("dell", 0, 3_500_000_000);
    let b = capacity::apply(
        &mut facts,
        &mut policy,
        cpu(32, Some(0.0), false),
        capacity::Limits::default(),
    )
    .unwrap();
    assert_eq!((b.slots_by_ram, b.limit), (0, Some(0)));
    assert_eq!(
        admit(&facts, &policy),
        Admission::Refuse("max_writers".into())
    );
}

/// Fixtures that drive `decide` with private proc counters and a fixed tick.
#[cfg(target_os = "linux")]
mod proc_fixture {
    use super::*;
    mod shadow_gaps;

    /// A live decision on a fixture host: 16 000 000 kB available (3 slots above the 3 GB floor
    /// at 4 GB each), one eligible item and a fresh codex quota row.
    const TICK: i64 = 1_800_000_000;
    struct Live {
        dir: tempfile::TempDir,
        env: Env,
        options: Options,
        ready: Value,
    }
    impl Live {
        fn new(host: &str, policy: &str) -> Self {
            let dir = pg_worker_core::git_test_support::main_checkout();
            let at = |name: &str| dir.path().join(name);
            fs::create_dir_all(at("proc")).unwrap();
            fs::write(
                at("proc/meminfo"),
                "MemTotal: 32000000 kB\nMemAvailable: 16000000 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
            )
            .unwrap();
            let mut stat = String::from("cpu 0 0 0 0\n");
            for index in 0..12 {
                stat.push_str(&format!("cpu{index} 0 0 0 0\n"));
            }
            fs::write(at("proc/stat"), stat).unwrap();
            fs::write(at("policy.toml"), format!("disk_floor_bytes = 1\n{policy}")).unwrap();
            fs::write(at("rules.md"), "rules").unwrap();
            let bin = at("bin");
            fs::create_dir_all(&bin).unwrap();
            pg_worker_core::executable_test_support::write_executable(
                bin.join("powershell.exe"),
                "#!/bin/sh\nexit 1\n",
            );
            let env = Env::from([
                ("PLANGRAPH_HOST_NAME".into(), host.into()),
                ("PATH".into(), bin.to_string_lossy().into()),
            ]);
            let options = Options {
                dry: true,
                readback: false,
                record_shadow: false,
                started: None,
                live: true,
                policy: at("policy.toml"),
                facts: at("facts.json"),
                rules: at("rules.md"),
                repo: dir.path().to_path_buf(),
                proc: at("proc"),
                open_psi: capacity::open_psi,
                clock: || TICK,
                disk_usage: |path| {
                    assert!(path.join("proc/meminfo").is_file());
                    Ok(20_000_000_000)
                },
                local_quota: |_, repo| {
                    assert!(repo.join("proc/meminfo").is_file());
                    Ok(
                        json!([{"provider":"codex","window_key":"w","remaining_percentage":80,
                        "created_at":TICK}]),
                    )
                },
                landing_backlog: backlog::sample,
                open_pulls: backlog::open_pulls,
                setting: None,
                policy_by_hand: false,
                read_at: std::time::Instant::now(),
            };
            let ready = json!({"items":[{"key":"plangraph:X","title":"x","priority":5,
                "created_at":"2026-01-01T00:00:00Z","state":"open","files":[]}]});
            Self {
                dir,
                env,
                options,
                ready,
            }
        }
        fn proc(&self, name: &str) -> PathBuf {
            self.dir.path().join("proc").join(name)
        }
        fn decide(&self) -> Value {
            self.decision().unwrap()
        }
        fn decision(&self) -> Result<Value, String> {
            self.decision_with_runs(&[])
        }
        fn decision_with_runs(&self, running: &[Run]) -> Result<Value, String> {
            self.decision_with_keeper(running, None)
        }
        fn decision_with_keeper(
            &self,
            running: &[Run],
            keeper: Option<&dyn Transport>,
        ) -> Result<Value, String> {
            let policy: Policy =
                toml::from_str(&fs::read_to_string(&self.options.policy).unwrap()).unwrap();
            decide(
                self.dir.path(),
                &self.env,
                &self.options,
                &self.dir.path().join("state"),
                policy,
                None,
                feeder_off(self.dir.path()),
                &self.ready,
                running,
                None,
                keeper,
            )
        }
    }
    const SATURATED: &str = "1000000.0 1000000.0 1000000.0 1/2 3\n";

    /// A live feeder can admit past the former CPU limit and explain each binding floor.
    #[test]
    fn measured_writer_capacity_uses_the_build_queue_work_disk_and_profile() {
        let mut live = Live::new("fixture", "[max_writers]\nfixture = 3\n");
        let profiles = live.options.repo.join("configuration/hosts");
        fs::create_dir_all(&profiles).unwrap();
        let profile = profiles.join("fixture.toml");
        fs::write(
            &profile,
            "host = 'fixture'\nmax_writers = 9\npool_slots = 1\n",
        )
        .unwrap();
        let mut runs = vec![
            Run {
                host: "fixture".into(),
                status: "running".into(),
                started: Some((TICK - 1) as f64),
                ..Run::default()
            };
            8
        ];
        let capped = live.decision_with_runs(&runs).unwrap();
        assert_eq!(capped["reason"], "max_writers", "{capped}");
        assert_eq!(capped["capacity"]["writer_limit"], 3);

        fs::write(&live.options.policy, "[max_writers]\nfixture = 10\n").unwrap();
        let admitted = live.decision_with_runs(&runs).unwrap();
        assert_eq!(admitted["decision"], "would_spawn", "{admitted}");
        assert_eq!(admitted["capacity"]["writer_limit"], 9);
        assert_eq!(admitted["capacity"]["build_queue_depth"], 0);

        let waiting: Run = serde_json::from_value(json!({
            "host":"fixture", "status":"running", "writer_place_released":true,
            "capacity_wait":{"phase":"fast-checks","reason":"fast_checks_busy: fixture slot",
                "since":TICK - 1,"attempt":1},
        }))
        .unwrap();
        runs.push(waiting);
        let queued = live.decision_with_runs(&runs).unwrap();
        assert_eq!(
            queued["reason"], "no_writer_place: build_queue_full",
            "{queued}"
        );
        assert_eq!(queued["capacity"]["build_queue_depth"], 1);
        runs.pop();

        live.options.disk_usage = |_| Ok(0);
        let disk = live.decision_with_runs(&runs).unwrap();
        assert_eq!(disk["reason"], "no_writer_place: work_disk", "{disk}");
    }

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

    /// A stale quota notice is preserved alongside genuine host refusals.
    #[test]
    fn kill_switch_unknown_host_and_stale_quota_are_listed_together() {
        let mut live = Live::new("fixture-unknown", "[max_writers]\ndell = 5\n");
        live.options.dry = false;
        let config = live.dir.path().join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("feeder.off"), "").unwrap();
        fs::write(
            config.join("quota-facts.json"),
            json!({"observed_at":TICK - 2000,"rows":[]}).to_string(),
        )
        .unwrap();
        live.options.local_quota = |_, _| Ok(json!([]));
        let row = live.decide();
        assert_eq!(row["reason"], "kill_switch");
        let reasons = row["refusals"].as_array().unwrap();
        assert_eq!(reasons.len(), 2, "{row}");
        assert_eq!(reasons[0], "kill_switch");
        assert_eq!(reasons[1], "unknown_host:fixture-unknown");
        assert!(row["notices"][0]
            .as_str()
            .unwrap()
            .starts_with("quota_stale:"));
        live.ready = json!({"items":[]});
        let idle = live.decide();
        assert_eq!(idle["decision"], "idle");
        assert_eq!(idle["refusals"], row["refusals"]);
    }

    /// Expired envelope and observation ages remain visible with a usable capacity sample.
    #[test]
    fn center_quota_drives_live_admission_and_preserves_capacity_when_stale() {
        let mut live = Live::new("dell", "[max_writers]\ndell = 5\n");
        live.options.local_quota = |_, repo| {
            assert!(repo.join("center-quota.json").is_file());
            Ok(json!([]))
        };
        let path = live.dir.path().join("center-quota.json");
        live.env.insert(
            "PLANGRAPH_QUOTA_FACTS".into(),
            path.to_string_lossy().into(),
        );
        let now = TICK;
        let write = |envelope_at, row_at| {
            fs::write(&path, json!({"observed_at":envelope_at, "rows":[
                {"provider":"codex:fixture","windowKey":"week","remainingPct":63,"timestamp":row_at}
            ]}).to_string()).unwrap();
        };
        let running = [Run {
            run_id: "run-after-sample".into(),
            host: "dell".into(),
            status: "running".into(),
            started: Some((now + 60) as f64),
            ..Run::default()
        }];
        let decide = || live.decision_with_runs(&running).unwrap();
        write(now - 10, now - 20);
        let fresh = decide();
        assert_eq!(fresh["decision"], "would_spawn", "{fresh}");
        assert_eq!(fresh["capacity"]["quota_remaining_percent"], 63.0);
        assert_eq!(fresh["capacity"]["observed_at"], now);
        assert_eq!(fresh["capacity"]["free_disk_bytes"], 20_000_000_000u64);
        assert_eq!(fresh["capacity"]["cpus"], 12);
        assert_eq!(fresh["capacity"]["running_writers"], 1);
        assert_eq!(fresh["capacity"]["free_ram_bytes"], 12_384_000_000u64);

        for (envelope_age, row_age, cause) in [
            (950, 20, "outside its freshness window"),
            (10, 11_000, "no usable codex observation"),
        ] {
            write(now - envelope_age, now - row_age);
            let stale = decide();
            assert_eq!(stale["decision"], "would_spawn", "{stale}");
            let reason = stale["notices"][0].as_str().unwrap();
            assert!(reason.starts_with("quota_stale:"), "{reason}");
            assert!(
                reason.contains(cause)
                    && reason.contains(&format!("snapshot age {envelope_age}s"))
                    && reason.contains(&format!("codex observation age {row_age}s")),
                "{reason}"
            );
            for key in ["running_writers", "free_ram_bytes", "slots_by_ram"] {
                assert_eq!(stale["capacity"][key], fresh["capacity"][key]);
            }
        }
        write(now - 10, now - 20);
        live.options.clock = || TICK + 900;
        let later = live.decision_with_runs(&running).unwrap();
        assert_eq!(later["decision"], "would_spawn", "{later}");
        assert!(later["notices"][0]
            .as_str()
            .unwrap()
            .contains("snapshot age 910s"));
    }

    #[test]
    fn cpu_pressure_refuses_above_the_limit_and_admits_at_the_limit() {
        let live = Live::new("dell", "[max_writers]\ndell = 5\n");
        fs::create_dir(live.proc("pressure")).unwrap();
        for (pressure, decision) in [(50.0, "would_spawn"), (70.15, "refused")] {
            fs::write(
                live.proc("pressure/cpu"),
                format!(
                "some avg10=1.0 avg60=30.0 avg300={pressure} total=4\nfull avg300=0.0 total=0\n"
            ),
            )
            .unwrap();
            let row = live.decide();
            assert_eq!(row["decision"], decision, "{row}");
            assert_eq!(row["capacity"]["cpu_pressure_avg300"], pressure);
            assert_eq!(row["capacity"]["cpu_pressure_source"], "psi");
            if decision == "refused" {
                assert_eq!(row["reason"], "cpu_pressure avg300=70.15 > 50");
            }
        }
    }

    /// Fresh Windows memory still caps a larger WSL sample before the usual RAM floor.
    #[test]
    fn on_wsl_the_windows_free_memory_less_its_floor_caps_the_sample() {
        let mut live = Live::new("dell", "[max_writers]\ndell = 5\n");
        live.env.insert("WSL_INTEROP".into(), "fixture".into());
        fs::write(
            live.proc("version"),
            "Linux version microsoft-standard-WSL2",
        )
        .unwrap();
        let exe = live.dir.path().join("bin/powershell.exe");
        pg_worker_core::executable_test_support::write_executable(
            &exe,
            "#!/bin/sh\nprintf '10000000\\r\\n'\n",
        );
        let row = live.decide();
        let capacity = &row["capacity"];
        assert_eq!(capacity["wsl_free_ram_bytes"], 16_384_000_000u64);
        assert_eq!(capacity["windows_free_ram_bytes"], 10_240_000_000u64);
        assert_eq!(capacity["windows_ram_source"], "live");
        assert_eq!(capacity["free_ram_bytes"], 4_240_000_000u64);
        assert_eq!(row["decision"], "refused");
        assert!(!live.dir.path().join("state").exists());
    }

    /// Without a Windows reading the normal WSL memory floor still determines admission.
    #[test]
    fn an_unreadable_windows_side_uses_wsl_memory_and_says_why() {
        let mut live = Live::new("dell", "[max_writers]\ndell = 5\n");
        live.env
            .insert("WSL_INTEROP".into(), "interop-fixture".into());
        let row = live.decide();
        assert_eq!(row["decision"], "would_spawn", "{row}");
        assert_eq!(row["capacity"]["slots_by_ram"], 3);
        assert!(row["notices"][0]
            .as_str()
            .unwrap()
            .starts_with("windows_ram_live_probe: powershell.exe:"));
    }

    /// The tick carries the observed backlog and stops before proposing a batch.
    #[test]
    fn landing_backlog_above_policy_refuses_a_shadow_launch() {
        let mut live = Live::new(
            "fixture-worker",
            "landing_backlog_max = 3\n[max_writers]\nfixture-worker = 5\n",
        );
        live.options.landing_backlog = |_, _, limit| backlog::project(limit.unwrap(), Ok(4));
        let row = live.decide();
        assert_eq!(row["decision"], "refused", "{row}");
        assert_eq!(row["reason"], "landing_backlog:4/3");
        assert_eq!(row["limits"]["landing_backlog"]["pending"], 4);
        assert!(row["would_start"].is_null());
    }

    /// An expired task sample falls back to WSL memory and reports the read failure.
    #[test]
    fn wsl_uses_the_windows_task_sample_without_powershell() {
        let mut live = Live::new("fixture-worker", "[max_writers]\nfixture-worker = 5\n");
        live.env.insert("WSL_INTEROP".into(), "fixture".into());
        let sample = live.dir.path().join("windows-ram.json");
        live.env.insert(
            "PLANGRAPH_WINDOWS_RAM_SAMPLE".into(),
            sample.to_string_lossy().into_owned(),
        );
        let write_sample = |at| {
            fs::write(
                &sample,
                json!({"at":at,"free_bytes":14_000_000_000u64}).to_string(),
            )
            .unwrap();
        };
        write_sample(TICK);
        let row = live.decide();
        assert_eq!(row["decision"], "would_spawn", "{row}");
        assert_eq!(row["capacity"]["windows_ram_source"], "windows_task");
        for at in [TICK - 301, TICK + 1] {
            write_sample(at);
            let row = live.decide();
            assert_eq!(row["decision"], "would_spawn", "{row}");
            assert!(row["notices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|reason| reason.as_str().unwrap().contains("windows_ram_unreadable:")));
        }
    }

    #[test]
    fn live_decision_reports_ram_budget_and_psi_pacing() {
        fn permission_denied(_: &Path) -> std::io::Result<fs::File> {
            Err(std::io::ErrorKind::PermissionDenied.into())
        }
        let mut live = Live::new("dell", "[max_writers]\ndell = 5\n");
        fs::write(live.proc("loadavg"), SATURATED).unwrap();
        // (pressure/cpu state, expected pacing): only a missing file paces by load. "not_a_dir"
        // makes the open fail with an error that is not NotFound; "permission_denied" injects
        // that error at the PSI open, whatever the file system or user (root included).
        for (state, paced) in [
            ("missing", true),
            ("valid", false),
            ("malformed", false),
            ("not_a_dir", false),
            ("permission_denied", false),
        ] {
            live.options.open_psi = if state == "permission_denied" {
                permission_denied
            } else {
                capacity::open_psi
            };
            let dir = live.proc("pressure");
            let _ = fs::remove_dir_all(&dir);
            let _ = fs::remove_file(&dir);
            match state {
                // The file stays absent for "permission_denied": a real open says NotFound
                // (paced), so only the injected error keeps `load_paced` false.
                "missing" | "permission_denied" => {}
                "not_a_dir" => fs::write(&dir, "").unwrap(),
                _ => {
                    fs::create_dir_all(&dir).unwrap();
                    let text = if state == "malformed" {
                        "garbage"
                    } else {
                        "some avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"
                    };
                    fs::write(dir.join("cpu"), text).unwrap();
                }
            }
            let row = live.decide();
            let c = &row["capacity"];
            assert_eq!(c["load_paced"], paced, "{state}");
            assert_eq!(c["slots_by_ram"], 3, "{state}");
            assert_eq!(
                c["new_writers_allowed"],
                if paced { 1 } else { 3 },
                "{state}"
            );
            assert_eq!(c["writer_limit"], if paced { 1 } else { 3 }, "{state}");
            assert_eq!(c["free_ram_bytes"], 16_384_000_000u64, "{state}");
            assert_eq!(c["ram_floor_bytes"], 3_000_000_000u64);
            assert_eq!(c["ram_per_writer_bytes"], 4_000_000_000u64);
            assert_eq!(c["load1"], 1_000_000.0);
            assert_eq!(row["decision"], "would_spawn", "{state}: {row}");
        }
    }
    #[test]
    fn live_decision_uses_ram_when_load_is_unavailable() {
        // With a nonbinding policy cap, RAM sets the limit when load is unavailable.
        let live = Live::new("fixture-worker", "[max_writers]\nfixture-worker = 5\n");
        for loadavg in [None, Some("garbage")] {
            if let Some(text) = loadavg {
                fs::write(live.proc("loadavg"), text).unwrap();
            }
            let row = live.decide();
            let c = &row["capacity"];
            assert_eq!(c["load1"], Value::Null);
            assert_eq!(c["load_paced"], false);
            assert_eq!(
                (&c["slots_by_ram"], &c["writer_limit"]),
                (&json!(3), &json!(3))
            );
            assert_eq!(row["decision"], "would_spawn", "{row}");
        }
    }
    #[test]
    fn live_decision_refuses_an_unlisted_host_by_name_with_its_ram_slots() {
        let live = Live::new("mystery", "[max_writers]\ndell = 5\n");
        fs::write(live.proc("loadavg"), "0.1 0.1 0.1 1/2 3\n").unwrap();
        let row = live.decide();
        let c = &row["capacity"];
        assert_eq!(row["reason"], "unknown_host:mystery");
        assert_eq!(c["slots_by_ram"], 3);
        assert_eq!(c["new_writers_allowed"], 0);
        assert_eq!(c["writer_limit"], Value::Null);
    }
    #[test]
    fn facts_file_keeps_the_configured_cap_and_refuses_an_unlisted_host_by_name() {
        let mut live = Live::new("mystery", "[max_writers]\ndell = 5\n");
        live.options.live = false;
        fs::write(
            &live.options.facts,
            json!({"host":"mystery","free_ram_bytes":86_000_000_000u64,
                "free_disk_bytes":20_000_000_000u64,"observed_at":TICK})
            .to_string(),
        )
        .unwrap();
        let row = live.decide();
        assert_eq!(row["reason"], "unknown_host:mystery");
        assert!(row.get("capacity").is_none());
    }
    /// The tick keeps the name the computer came in with long enough to find its own entry.
    #[test]
    fn a_tick_takes_the_cap_listed_under_the_name_the_computer_came_in_with() {
        let policy = "[host_aliases]\nfixture-alias = \"fixture-host\"\n\
                      [max_writers]\nfixture-host = 1\nfixture-alias = 2\n";
        let live = Live::new("fixture-alias", policy);
        fs::write(live.proc("loadavg"), "0.1 0.1 0.1 1/2 3\n").unwrap();
        let row = live.decide();
        assert_eq!(row["host"], "fixture-host", "{row}");
        assert_eq!(row["capacity"]["writer_limit"], 2, "{row}");
        assert_eq!(row["slots"], 1, "{row}");
    }
}
