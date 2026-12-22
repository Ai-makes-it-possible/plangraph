use super::*;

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
#[test]
fn feed_command_applies_shared_ranking_and_records_placement() {
    let feeder = Feeder::new("fixture-local");
    let registry_host = |id, class, role| {
        json!({
            "id":id,"class":class,"roles":[role],"transport":"local","os":"linux",
            "aliases": if id == "fixture-local" { vec!["FiXtUrE-Alias"] } else { vec![] },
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

    let live_attempt = feeder.mechanical_command(FIXED_FACTS).output().unwrap();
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

/// Register this host and its peer at `path`, with a reading that ranks the peer first.
fn rank_peer_first(feeder: &Feeder, path: &str) {
    let registry_host = |id| {
        json!({
            "id":id,"roles":["implement"],"aliases":[],"transport":"local","os":"linux",
            "state_dir":feeder.at(".local/state/plangraph"),
            "caps":{"max_runs":1,"max_writers":1,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1,"repos":{}
        })
    };
    feeder.write(
        path,
        json!({"version":1,"self":"fixture-local","hosts":[
            registry_host("fixture-local"),
            registry_host("fixture-peer")
        ]})
        .to_string(),
    );
    let relative = ".local/state/plangraph/placement-shadow/implement.json";
    fs::create_dir_all(feeder.at(relative).parent().unwrap()).unwrap();
    let now = chrono::Utc::now().timestamp();
    feeder.write(
        relative,
        json!({
            "now":0,"class":"writer","demand":{"mem_mb":4096,"cores":1.0},
            "hosts":[host("fixture-local",now,0.5,2048),host("fixture-peer",now,0.5,8000)]
        })
        .to_string(),
    );
}

/// The dry tick must leave the peer's placement win to the peer.
fn assert_peer_ranked_first(feeder: &Feeder) {
    let (_, row) = feeder.feed("", &[FIXED_FACTS, &["--dry-run"]].concat());
    assert_eq!(row["placement"]["winner"], "fixture-peer", "{row}");
    assert_eq!(row["reason"], "another_host_ranked_first", "{row}");
}

/// Shared placement ranks the hosts of the registry the site file names.
#[test]
fn shared_placement_reads_the_registry_the_site_file_names() {
    let feeder = Feeder::new("fixture-local");
    rank_peer_first(&feeder, "fleet.json");
    feeder.write(
        &format!("{CONFIG}/site.toml"),
        "[paths]\nhosts = \"~/fleet.json\"\n",
    );
    assert_peer_ranked_first(&feeder);
}

/// A policy alias never makes two registry hosts one.
#[test]
fn a_policy_alias_onto_the_peer_leaves_its_win_the_peers() {
    let feeder = Feeder::new("fixture-local");
    rank_peer_first(&feeder, &format!("{CONFIG}/hosts.json"));
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    feeder.write(
        "policy.toml",
        format!("{policy}\n[host_aliases]\nfixture-local = \"fixture-peer\"\n"),
    );
    assert_peer_ranked_first(&feeder);
}
