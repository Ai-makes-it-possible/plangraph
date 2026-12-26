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
            "now":now,"class":"writer","demand":{"mem_mb":4096,"cores":1.0},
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

    let live = format!("{state}/placement-shadow/implement-live.json");
    feeder.write(&live, "{");
    assert_eq!(tick()["placement"]["winner"], "fixture-local");
    let registry_path = format!("{CONFIG}/hosts.json");
    let unbounded = fs::read_to_string(feeder.at(&registry_path)).unwrap();
    for (field, value, reason) in [
        ("max_load_per_core", json!(0.15), "load/core"),
        ("min_free_gb", json!(220), "work disk"),
    ] {
        let mut registry: Value = serde_json::from_str(&unbounded).unwrap();
        registry["hosts"][0]["caps"][field] = value;
        feeder.write(&registry_path, registry.to_string());
        let row = tick();
        assert_eq!(row["placement"]["winner"], "fixture-peer", "{row}");
        let local = &row["placement"]["candidates"]["fixture-local"];
        assert!(
            local["refusal"].as_str().unwrap().contains(reason),
            "{local}"
        );
    }
    feeder.write(&registry_path, unbounded);
    fs::remove_file(feeder.at(&live)).unwrap();

    let mut pressured = request(7400);
    pressured["hosts"][0]["psi_io_avg10"] = json!(45.0);
    feeder.write(&relative, pressured.to_string());
    assert_eq!(tick()["placement"]["winner"], "fixture-peer");

    let mut delayed = request(7400);
    delayed["hosts"][1] = json!({"host":"fixture-peer","ts":0,"mem_floor_mb":1024,
        "reachable":false,"placement_open":true});
    feeder.write(&relative, delayed.to_string());
    let partial = tick();
    assert_eq!(partial["decision"], "would_spawn", "{partial}");
    assert_eq!(partial["placement"]["winner"], "fixture-local", "{partial}");
    assert_eq!(
        partial["placement"]["candidates"]["fixture-peer"]["refusal"],
        "unknown: host unreachable"
    );

    delayed["now"] = json!(now - 121);
    delayed["hosts"][0]["ts"] = json!(now - 121);
    delayed["hosts"][2]["ts"] = json!(now - 121);
    feeder.write(&relative, delayed.to_string());
    let expired = tick();
    assert_eq!(expired["decision"], "would_spawn", "{expired}");
    assert_eq!(expired["placement"]["evaluated"], false, "{expired}");

    let mut failed = delayed.clone();
    failed["now"] = json!(now - 122);
    failed["hosts"][0]["ts"] = json!(now - 122);
    failed["hosts"][0]["release"] = json!({
        "launch_protocol":1,"run_record_schema":1,"placement_record_schema":1,
        "activation":"failed","installed_at":now-300,"behind_main":0
    });
    feeder.write(&live, failed.to_string());
    let refused = tick();
    assert_eq!(refused["decision"], "refused", "{refused}");
    assert_eq!(refused["placement"]["evaluated"], true, "{refused}");
    let mut unknown = delayed.clone();
    unknown["hosts"][0]["release"] = failed["hosts"][0]["release"].clone();
    unknown["hosts"][0]["release"]["activation"] = json!("unknown");
    feeder.write(&relative, unknown.to_string());
    let refused = tick();
    assert_eq!(refused["decision"], "refused", "{refused}");
    assert_eq!(
        refused["placement"]["candidates"]["fixture-local"]["refusal"],
        "failed activation of the installed release"
    );
    unknown["hosts"][0]["release"]["activation"] = json!("active");
    feeder.write(&relative, unknown.to_string());
    let recovered = tick();
    assert_eq!(recovered["decision"], "would_spawn", "{recovered}");
    assert_eq!(recovered["placement"]["evaluated"], false, "{recovered}");
    feeder.write(&relative, delayed.to_string());
    fs::remove_file(feeder.at(&live)).unwrap();

    let held = pg_worker_core::worker_host::Store::new(&feeder.at(state), "fixture-local").unwrap();
    held.set_maintenance(now as u64, now as u64 + 600).unwrap();
    assert_eq!(tick()["decision"], "refused");
    fs::remove_file(feeder.at(state).join("worker-hosts/fixture-local.json")).unwrap();

    delayed["hosts"][1] = delayed["hosts"][0].clone();
    delayed["hosts"][1]["host"] = json!("fixture-peer");
    delayed["hosts"][0] = json!({"host":"fixture-local","ts":0,"mem_floor_mb":1024,
        "reachable":false,"placement_open":true});
    feeder.write(&relative, delayed.to_string());
    let local_unknown = tick();
    assert_eq!(local_unknown["decision"], "refused", "{local_unknown}");

    delayed["now"] = json!(now);
    delayed["hosts"][1] = delayed["hosts"][0].clone();
    delayed["hosts"][1]["host"] = json!("fixture-peer");
    feeder.write(&relative, delayed.to_string());
    let unknown = tick();
    assert_eq!(unknown["decision"], "refused", "{unknown}");
    assert_eq!(unknown["placement"]["evaluated"], true, "{unknown}");

    feeder.write(&relative, request(7400).to_string());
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
