use super::*;
#[path = "fleet_collect.rs"]
mod fleet_collect;

/// A complete placement reading for the command's two writer candidates.
fn host(id: &str, now: i64, load: f64, memory: u64) -> Value {
    json!({
        "host":id,"ts":now,"reachable":true,"placement_open":true,
        "mem_total_mb":65536,"mem_available_mb":memory,"mem_floor_mb":1024,
        "cpus":8,"load1":load,"psi_cpu_avg10":0,"psi_mem_avg10":0,"swap_in_pages_per_s":0,
        "work_free_bytes":200_u64<<30,"cargo_free_bytes":190_u64<<30,"cargo_slots_free":1,
        "capabilities":{"checked_at":now,"sandbox_ok":true,"tools_ok":true,
            "tokens_ok":true,"trust_ok":true,"keeper_ok":true,"run_root_ok":true}
    })
}

/// The actual feed command allows the local winner, refuses other winners, and reports coverage.
#[cfg(target_os = "linux")]
#[test]
fn feed_command_applies_shared_ranking_and_records_placement() {
    let feeder = Feeder::new("fixture-local");
    // A writer host lists a build drive; without one every start on it is refused.
    let build = feeder.at("build-mount");
    fs::create_dir_all(build.join("plangraph/cargo-target")).unwrap();
    let policy_path = feeder.at("policy.toml");
    let mut policy = fs::read_to_string(&policy_path).unwrap();
    policy.push_str("\n[host_aliases]\nFiXtUrE-Alias = \"fixture-local\"\n");
    fs::write(&policy_path, policy).unwrap();
    let registry_host = |id, class, role| {
        json!({
            "id":id,"class":class,"roles":[role],"aliases":[],"transport":"local","os":"linux",
            "state_dir":feeder.at(".local/state/plangraph"),
            "caps":{"max_runs":1,"max_writers":1,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1,"repos":{}
        })
    };
    feeder.write(
        &format!("{CONFIG}/hosts.json"),
        json!({"version":1,"self":"fixture-local","hosts":[
            registry_host("fixture-local","worker","implement"),
            registry_host("fixture-peer","workstation","implement"),
            registry_host("fixture-missing","worker","implement"),
            registry_host("fixture-other","worker","review")
        ]})
        .to_string(),
    );
    let state = ".local/state/plangraph";
    let relative = format!("{state}/placement-shadow/implement.json");
    fs::create_dir_all(feeder.at(&relative).parent().unwrap()).unwrap();
    let now = chrono::Utc::now().timestamp();
    let request = |peer_memory| {
        json!({
            "now":0,"class":"writer","demand":{"mem_mb":4096,"cores":1.0},
            "hosts":[host("fixture-local",now,0.5,8000),host("fixture-peer",now,3.5,peer_memory),
                     host("fixture-other",now,0.0,64000)]
        })
    };
    let args = [FIXED_FACTS, &["--dry-run", "--record-shadow"]].concat();
    let tick = || {
        let output = feeder
            .feed_command()
            .env("PLANGRAPH_HOST_NAME", "FIXTURE-ALIAS.")
            .env("PG_TEST_BUILD_MOUNT", &build)
            .args(&args)
            .output()
            .unwrap();
        assert!(!feeder.at("unexpected").exists());
        let row = tick_row(&output);
        assert_eq!(row["host"], "fixture-local", "{row}");
        row
    };

    let missing = tick();
    assert_eq!(missing["decision"], "would_spawn", "{missing}");
    assert_eq!(missing["placement"]["evaluated"], false);
    assert_eq!(
        missing["placement"]["candidates"]["fixture-peer"]["rank"],
        Value::Null
    );

    feeder.write(&relative, request(7400).to_string());
    let local = tick();
    assert_eq!(local["decision"], "would_spawn", "{local}");
    assert_eq!(local["placement"]["winner"], "fixture-local", "{local}");
    let placement = &local["placement"];
    assert_eq!(placement["candidates"]["fixture-local"]["rank"], 1);
    assert_eq!(
        placement["candidates"]["fixture-peer"]["load_per_core"],
        3.5 / 8.0
    );
    assert_eq!(
        placement["candidates"]["fixture-peer"]["free_memory_mb"],
        7400
    );
    assert_eq!(
        placement["candidates"]["fixture-peer"]["build_free_bytes"],
        190_u64 << 30
    );
    assert_eq!(
        placement["candidates"]["fixture-peer"]["running_writers"],
        0
    );
    assert_eq!(
        placement["candidates"]["fixture-missing"]["refusal"],
        "shared placement reading unavailable"
    );
    assert!(placement["candidates"].get("fixture-other").is_none());
    assert_eq!(local["would_start"][0]["placement"], *placement);
    let history: Value =
        serde_json::from_slice(&fs::read(feeder.at(STATE).join("shadow.json")).unwrap()).unwrap();
    assert_eq!(history[1]["placement"], *placement);

    for i in 0..10 {
        let path = format!("{state}/runs/run-sample{i}/record.json");
        fs::create_dir_all(feeder.at(&path).parent().unwrap()).unwrap();
        feeder.write(
            &path,
            json!({"run_id":format!("run-sample{i}"),"status":"completed",
            "role":"implement","host":"fixture-local","started":now-100-i,"ended":now-50-i,
            "peak_rss_mb":8192,"cpu_seconds":50})
            .to_string(),
        );
    }
    let peer = tick();
    assert_eq!(peer["placement"]["winner"], "fixture-peer", "{peer}");
    assert_eq!(peer["decision"], "refused", "{peer}");
    assert!(
        peer["refusals"]
            .as_array()
            .unwrap()
            .contains(&json!("another_host_ranked_first")),
        "{peer}"
    );
    assert!(peer["placement"]["candidates"]["fixture-local"]["refusal"]
        .as_str()
        .unwrap()
        .contains("need"));

    let live_attempt = feeder
        .mechanical_command(FIXED_FACTS)
        .env("PG_TEST_BUILD_MOUNT", &build)
        .output()
        .unwrap();
    let admitted = tick_row(&live_attempt);
    assert_eq!(admitted["decision"], "refused", "{admitted}");
    assert!(admitted["refusals"]
        .as_array()
        .unwrap()
        .contains(&json!("another_host_ranked_first")));
    assert_eq!(admitted["placement"], peer["placement"]);

    feeder.write(&relative, request(2048).to_string());
    let refused = tick();
    assert_eq!(refused["placement"]["winner"], Value::Null);
    assert!(
        refused["refusals"]
            .as_array()
            .unwrap()
            .contains(&json!("shared_placement_refused")),
        "{refused}"
    );
    assert!(!feeder.at("claims").exists());
    assert!(!feeder.at("spawns").exists());
}

/// A tick on a controller goes on with the workers' readings and proposes the free worker; the
/// controller is never a candidate, and a controller that sees no worker still stands aside.
#[cfg(target_os = "linux")]
#[test]
fn a_controller_tick_proposes_the_free_worker_and_never_itself() {
    let feeder = Feeder::new("fixture-controller");
    let registry_host = |id, role| {
        json!({
            "id":id,"class":"worker","roles":[role],"aliases":[],"transport":"local","os":"linux",
            "state_dir":feeder.at(".local/state/plangraph"),
            "caps":{"max_runs":1,"max_writers":1,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1,"repos":{}
        })
    };
    let write_registry = |hosts: Vec<Value>| {
        feeder.write(
            &format!("{CONFIG}/hosts.json"),
            json!({"version":1,"self":"fixture-controller","hosts":hosts}).to_string(),
        );
    };
    let controller = registry_host("fixture-controller", "orchestrate");
    write_registry(vec![controller.clone()]);
    let args = [FIXED_FACTS, &["--dry-run"]].concat();
    let tick = || tick_row(&feeder.feed_command().args(&args).output().unwrap());
    let alone = tick();
    assert_eq!(alone["reason"], "non_writer_host", "{alone}");

    let policy_path = feeder.at("policy.toml");
    let mut policy = fs::read_to_string(&policy_path).unwrap();
    policy.push_str("fixture-busy = 1\nfixture-free = 1\n");
    fs::write(&policy_path, policy).unwrap();
    write_registry(vec![
        controller,
        registry_host("fixture-busy", "implement"),
        registry_host("fixture-free", "implement"),
    ]);
    let relative = ".local/state/plangraph/placement-shadow/implement.json";
    fs::create_dir_all(feeder.at(relative).parent().unwrap()).unwrap();
    let now = chrono::Utc::now().timestamp();
    feeder.write(
        relative,
        json!({
            "now":0,"class":"writer","demand":{"mem_mb":4096,"cores":1.0},
            "hosts":[host("fixture-busy",now,3.5,8000),host("fixture-free",now,0.5,16000),
                     host("fixture-controller",now,0.0,64000)]
        })
        .to_string(),
    );
    let row = tick();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["host"], "fixture-free", "{row}");
    assert_eq!(row["placement"]["winner"], "fixture-free", "{row}");
    assert!(row["placement"]["candidates"]
        .get("fixture-controller")
        .is_none());
    assert!(!feeder.at("claims").exists());

    // A worker that sleeps (its reading says unreachable) is never proposed, however free it was;
    // with every worker asleep nothing is proposed and the controller stays out.
    let asleep = |id, load, memory| {
        let mut reading = host(id, now, load, memory);
        reading["reachable"] = json!(false);
        reading
    };
    let readings = |free: Value, busy: Value| {
        json!({"now":0,"class":"writer","demand":{"mem_mb":4096,"cores":1.0},
            "hosts":[busy,free,host("fixture-controller",now,0.0,64000)]})
        .to_string()
    };
    feeder.write(
        relative,
        readings(
            asleep("fixture-free", 0.5, 16000),
            host("fixture-busy", now, 3.5, 8000),
        ),
    );
    let row = tick();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["host"], "fixture-busy", "{row}");
    feeder.write(
        relative,
        readings(
            asleep("fixture-free", 0.5, 16000),
            asleep("fixture-busy", 3.5, 8000),
        ),
    );
    let row = tick();
    assert_ne!(row["decision"], "would_spawn", "{row}");
    assert!(!feeder.at("claims").exists());
}
