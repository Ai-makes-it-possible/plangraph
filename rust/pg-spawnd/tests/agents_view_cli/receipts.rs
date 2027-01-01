// Settings receipts through the real inventory command.

/// A complete admission entry, with explicit limits and an optional warm-up ramp.
fn admission_host(id: &str, aliases: &[&str], floor: u64) -> Value {
    json!({"id":id,"aliases":aliases,"transport":"local","os":"linux",
        "state_dir":"/var/empty","caps":{"max_runs":99,"max_writers":1,
            "max_seats":1,"max_sessions":1,"mem_floor_mb":floor},
        "warmup":{"warmup_s":1,"ramp_mb":{"implement":512}},"session_mb":128,
        "roles":["implement"],"repos":{}})
}

/// Run the inventory command with independent admission and overflow directories.
fn receipt_command(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command
        .arg("agents-view")
        .env_clear()
        .env("HOME", home)
        .env("HOSTNAME", "near")
        .env("PATH", home)
        .env("PLANGRAPH_AGENTS_PROC", home)
        .env("XDG_CONFIG_HOME", home.join("admission"))
        .env(
            "PLANGRAPH_OVERFLOW_HOSTS",
            home.join("routing/overflow.json"),
        )
        .env("PLANGRAPH_SPAWN_STATE", home.join("state"))
        .env("PLANGRAPH_SCRUB_WORDS", home.join("words"))
        .env("PLANGRAPH_AGENTS_TIMEOUT_S", "6");
    command
}

/// The private inventory's path, relative to the collector's home.
const STORED: &str = ".local/state/plangraph/agents-view.json";
const WATERMARK: &str = "$latest_collection";

#[test]
fn service_receipt_reports_the_sampled_policy_after_the_registry_changes() {
    use pg_worker_core::{fleet_collect, hosts::HostRegistry};
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let state = path.join("state");
    fs::create_dir(&state).unwrap();
    fs::write(path.join("words"), "").unwrap();
    let registry = |floor| {
        let mut host = admission_host("near", &[], floor);
        host["caps"]["max_writers"] = 4.into();
        host["writer_places"] = 2.into();
        json!({"version":1,"self":"near","hosts":[host]})
    };
    let config = "admission/plangraph/hosts.json";
    put(path, config, registry(1024));
    let used = HostRegistry::load(&path.join(config)).unwrap();
    let publish = |at| {
        fleet_collect::publish(
            &state,
            &used,
            || at,
            |_| Ok(fixture_observation(at)),
            |_| Err("fixture readiness unavailable".into()),
        )
        .unwrap();
    };
    let now = chrono::Utc::now().timestamp();
    let at = now - 20;
    put(path, config, registry(2048));
    let collect = || {
        let reply = receipt_command(path)
            .args(["--local", "--json", "--settings-receipts"])
            .output()
            .unwrap();
        assert!(reply.status.success(), "{reply:?}");
        serde_json::from_slice::<Value>(&reply.stdout).unwrap()
    };
    let load = |reply: Value, cap: &str| {
        reply["settings_loads"]["near"]
            .as_array()
            .expect("placement service must supply a private receipt")
            .iter()
            .find(|load| load["values"][0]["key"][3] == cap)
            .unwrap()
            .clone()
    };
    publish((now - 300) as u64);
    let stale = load(collect(), "mem_floor_mb");
    assert_eq!(stale["at"], now - 300);
    assert_eq!(stale["stale"], true);
    publish(at as u64);
    for reply in [collect(), collect()] {
        let floor = load(reply.clone(), "mem_floor_mb");
        assert_eq!(floor["values"][0]["value"], 1024);
        assert_eq!(floor["at"], at);
        assert_ne!(floor["stale"], true);
        assert_eq!(load(reply, "max_writers")["values"][0]["value"], 2);
    }
    let output = receipt_command(path)
        .args(["--local", "--json", "--write"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let public: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(public.get("settings_loads").is_none());
    let stored: Value = serde_json::from_slice(&fs::read(path.join(STORED)).unwrap()).unwrap();
    assert_eq!(load(stored, "mem_floor_mb")["at"], at);
}

fn fixture_observation(at: u64) -> pg_worker_core::fleet_collect::Observation {
    use pg_worker_core::{fleet_collect::Observation, host_probe::HostProbe};
    Observation {
        probe: HostProbe {
            ts_ms: at * 1000,
            host_id: "near".into(),
            os: "linux".into(),
            mem_total_mb: 8192,
            mem_available_mb: 4096,
            swap_total_mb: 0,
            swap_free_mb: 0,
            cpus: 4,
            load1: Some(0.1),
            load5: None,
            load15: None,
            psi_mem_avg10: None,
            psi_cpu_avg10: None,
            swap_in_pages: None,
        },
        swap_in_pages_per_s: None,
        disk_pct: None,
        runs: 0,
        ready: 0,
        running_writers: Some(0),
        writer_inventory_error: None,
        sessions: Default::default(),
        oom_kill: None,
        top_rss: Vec::new(),
    }
}

/// Read the collection clock independently of each receipt's answer time.
fn watermark(loads: &Value) -> i64 {
    loads[WATERMARK].as_i64().filter(|at| *at > 0).unwrap()
}

/// One persisted registry reading under the name the answering computer used.
fn receipt(host: &str, at: i64, cap: &str, value: u64) -> Value {
    json!({"source":"writer_placement_v1","file":"hosts.json","host":host,"at":at,
        "values":[{"key":["hosts",host,"caps",cap],"value":value}]})
}

/// A changed registry alone supplies neither a service value nor a new answer time.
#[test]
fn changing_admission_file_does_not_answer_for_a_silent_service() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    fs::create_dir(path.join("state")).unwrap();
    fs::write(path.join("words"), "").unwrap();
    put(
        path,
        "admission/plangraph/hosts.json",
        json!({"version":1,"self":"near","hosts":[admission_host("near", &[], 2048)]}),
    );
    let at = chrono::Utc::now().timestamp() - 20;
    let earlier = receipt("near", at, "mem_floor_mb", 1024);
    put(
        path,
        STORED,
        json!({"hosts":[],"settings_loads":{"near":[earlier]}}),
    );

    let result = receipt_command(path)
        .args(["--local", "--write", "--json"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let stored: Value = serde_json::from_slice(&fs::read(path.join(STORED)).unwrap()).unwrap();
    let mut stale = earlier;
    stale["stale"] = true.into();
    assert_eq!(stored["settings_loads"]["near"], json!([stale]));
}

#[test]
fn retained_receipts_stay_private_and_removed_ramps_leave_the_inventory() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let registry = |floor| {
        json!({"version":1,"self":"near",
        "hosts":[admission_host("near", &[], floor)]})
    };
    put(path, "admission/plangraph/hosts.json", registry(1024));
    fs::create_dir(path.join("state")).unwrap();
    fs::write(path.join("words"), "re:^near$\n").unwrap();
    let run = |flags: &[&str]| {
        let result = receipt_command(path).args(flags).output().unwrap();
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let default = run(&["--local", "--json"]);
    assert_eq!(default["hosts"][0]["host"], "[redacted]");
    assert!(!default.to_string().contains("settings_loads"));
    assert!(!default.to_string().contains("near"));
    let private = run(&["--local", "--json", "--settings-receipts"]);
    assert_eq!(private["hosts"][0]["host"], "[redacted]");
    assert!(private.get("settings_loads").is_none());
    let limit = |data: &Value, suffix: &str| {
        data["settings_loads"]["near"]
            .as_array()
            .unwrap()
            .iter()
            .find(|load| load["values"][0]["key"].as_array().unwrap().last().unwrap() == suffix)
            .unwrap()
            .clone()
    };
    let at = chrono::Utc::now().timestamp() - 20;
    let mut report = receipt("near", at, "mem_floor_mb", 1024);
    report["values"].as_array_mut().unwrap().extend([
        json!({"key":["hosts","near","caps","max_runs"],"value":99}),
        json!({"key":["hosts","near","warmup","ramp_mb","implement"],"value":512}),
    ]);
    put(
        path,
        STORED,
        json!({"hosts":[],"settings_loads":{"near":[report]}}),
    );
    let written = run(&["--local", "--json", "--write"]);
    assert_eq!(keys(&written), ["generated_at", "hosts"]);
    let stored = || serde_json::from_slice::<Value>(&fs::read(path.join(STORED)).unwrap()).unwrap();
    assert_eq!(limit(&stored(), "mem_floor_mb")["values"][0]["value"], 1024);
    assert_eq!(limit(&stored(), "max_runs")["values"][0]["value"], 99);
    assert_eq!(limit(&stored(), "implement")["at"], at);
    let mut changed = registry(2048);
    changed["hosts"][0]["warmup"]["ramp_mb"] = json!({});
    put(path, "admission/plangraph/hosts.json", changed);
    run(&["--local", "--json", "--write"]);
    assert!(stored()["settings_loads"]["near"]
        .as_array()
        .unwrap()
        .iter()
        .all(|load| load["values"][0]["key"].as_array().unwrap().last().unwrap() != "implement"));
    let mut expired = stored()["settings_loads"].clone();
    assert_eq!(limit(&stored(), "mem_floor_mb")["values"][0]["value"], 1024);
    for load in expired["near"].as_array().unwrap() {
        assert_eq!(load["at"], at);
        assert_eq!(load["stale"], true);
    }
    put(
        path,
        "admission/plangraph/hosts.json",
        json!({"self":"near","hosts":[{
            "id":"near","caps":{"max_runs":12}
        }]}),
    );
    let invalid = run(&["--local", "--json", "--settings-receipts"]);
    assert_eq!(invalid["hosts"][0]["readable"], true);
    assert!(invalid.get("settings_loads").is_none());
    for missing in [false, true] {
        if missing {
            fs::remove_file(path.join("admission/plangraph/hosts.json")).unwrap();
        }
        let previous = watermark(&expired);
        run(&["--local", "--write", "--json"]);
        let actual = stored();
        let loads = &actual["settings_loads"];
        let latest = watermark(loads);
        assert!(latest > previous);
        expired[WATERMARK] = latest.into();
        assert_eq!(loads, &expired);
    }
}

#[test]
fn public_agent_schema_refuses_a_settings_receipt_field() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    fs::write(path.join("words"), "re:^near$\n").unwrap();
    put(
        path,
        STORED,
        json!({"hosts":[{"host":"near","readable":true,"agents":[]}],
        "settings_loads":{"near":[{"file":"hosts.json","host":"near","at":20,
            "values":[{"key":["hosts","near","caps","max_runs"],"value":1}]}]}}),
    );
    let result = receipt_command(path).arg("--publish").output().unwrap();
    assert!(result.status.success(), "{result:?}");
    let published: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(keys(&published), ["generated_at", "hosts"]);
    assert_eq!(published["hosts"][0]["host"], "[redacted]");
    assert!(!published.to_string().contains("near"));
}

#[test]
fn remote_history_uses_admission_names_and_rejects_future_answers() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    fs::create_dir(path.join("state")).unwrap();
    fs::write(path.join("words"), "").unwrap();
    put(
        path,
        "routing/overflow.json",
        json!({"hosts":{"former":{"ssh":"far.invalid","spawner_src":"/var/empty"}}}),
    );
    put(
        path,
        "admission/plangraph/hosts.json",
        json!({"version":1,"self":"near","hosts":[
            admission_host("near", &[], 1024), admission_host("far", &["former"], 1024)
        ]}),
    );
    let now = chrono::Utc::now().timestamp();
    put(
        path,
        STORED,
        json!({"hosts":[],"settings_loads":{
            "former":[receipt("former", now - 20, "max_runs", 9),
                receipt("former", now - 30, "max_writers", 5)],
            "far":[receipt("far", now + 3000, "max_writers", 100)]
        }}),
    );
    let collect = |at, legacy| {
        let mut answer = receipt("former", at, "max_runs", 11);
        if legacy {
            answer.as_object_mut().unwrap().remove("source");
        }
        let reply = json!({"hosts":[{"readable":true,"agents":[]}],
            "settings_loads":{"former":[answer]}});
        let script = format!("#!/bin/sh\n[ $# -gt 0 ] || exit 0\nprintf '%s' '{reply}'\n");
        pg_worker_core::executable_test_support::write_ready_script(path, "ssh", &script);
        let result = receipt_command(path).arg("--write").output().unwrap();
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<Value>(&fs::read(path.join(STORED)).unwrap()).unwrap()
    };
    let future = collect(now + 3000, false);
    let loads = |data: &Value| data["settings_loads"]["far"].clone();
    assert!(future["settings_loads"].get("former").is_none());
    assert_eq!(loads(&future)[0]["at"], now - 20);
    assert_eq!(loads(&future)[0]["stale"], true);
    assert_eq!(loads(&future)[1]["at"], now - 30);
    let current = collect(now - 5, false);
    assert_eq!(current["hosts"][1]["readable"], true);
    assert!(current["settings_loads"].get("former").is_none());
    let latest = watermark(&current["settings_loads"]);
    assert!(latest > watermark(&future["settings_loads"]));
    let mut accepted = receipt("far", now - 5, "max_runs", 11);
    accepted["collection_started_at"] = latest.into();
    assert_eq!(loads(&current)[0], accepted);
    let mut retained = receipt("far", now - 30, "max_writers", 5);
    retained["stale"] = true.into();
    assert_eq!(loads(&current)[1], retained);

    let legacy = collect(now, true);
    assert_eq!(legacy["hosts"][1]["readable"], true);
    assert!(watermark(&legacy["settings_loads"]) > latest);
    accepted["stale"] = true.into();
    assert_eq!(loads(&legacy), json!([accepted, retained]));
}

#[test]
fn a_writer_reads_the_previous_inventory_under_the_write_lock() {
    use pg_worker_core::lockfile::lock_private;
    use std::{process::Stdio, thread, time::Duration};

    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    fs::create_dir(path.join("state")).unwrap();
    fs::write(path.join("words"), "").unwrap();
    put(
        path,
        "admission/plangraph/hosts.json",
        json!({"version":1,"self":"near","hosts":[
            admission_host("near", &[], 1024), admission_host("far", &[], 1024)
        ]}),
    );
    put(path, STORED, json!({"hosts":[]}));
    let stored = path.join(STORED);
    let lock = lock_private(&stored.with_extension("lock"), Duration::ZERO).unwrap();
    let mut waiting = receipt_command(path)
        .args(["--local", "--write"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    // Give the waiting collector a chance to finish measuring in an earlier clock second.
    thread::sleep(Duration::from_millis(1500));
    assert!(waiting.try_wait().unwrap().is_none());
    let newer = chrono::Utc::now();
    let started = newer.timestamp_nanos_opt().unwrap();
    let mut accepted = receipt("far", newer.timestamp(), "max_runs", 11);
    accepted["collection_started_at"] = started.into();
    let mut answer = json!({"hosts":[],"settings_loads":{"far":[accepted]}});
    answer["settings_loads"][WATERMARK] = started.into();
    pg_worker_core::run::record_io::atomic_write_private(&stored, answer.to_string().as_bytes())
        .unwrap();
    drop(lock);
    assert!(waiting.wait().unwrap().success());
    let inventory: Value = serde_json::from_slice(&fs::read(stored).unwrap()).unwrap();
    let loads = &inventory["settings_loads"];
    assert_eq!(watermark(loads), started);
    assert_eq!(loads["far"], answer["settings_loads"]["far"]);
    for load in loads["near"].as_array().into_iter().flatten() {
        assert!(load["collection_started_at"].as_i64().unwrap() < started);
        assert_eq!(load["stale"], true);
    }
}
