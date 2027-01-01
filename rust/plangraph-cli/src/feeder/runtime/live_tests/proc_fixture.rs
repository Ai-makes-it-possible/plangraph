use super::*;
include!("proc_fixture/readback.rs");
include!("proc_fixture/capacity_cases.rs");
mod shadow_gaps;
mod shipped_order;
mod writer_takeover;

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
            trial_pick: false,
            pick_observed: chrono::Utc::now(),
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
            writer_route: writer_order::route,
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
            false,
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
    let write =
        |envelope_at, row_at| {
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
