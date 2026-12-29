use super::*;

fn host(name: &str, load: f64, free: u64) -> Value {
    json!({"host":name,"ts":1000,"reachable":true,"placement_open":true,
        "mem_total_mb":65536,"mem_available_mb":free,"mem_floor_mb":4096,
        "cpus":8,"load1":load,"swap_in_pages_per_s":0,"psi_mem_avg10":0,
        "work_free_bytes":200_u64<<30,"cargo_free_bytes":190_u64<<30,
        "capabilities":{"checked_at":1000,"sandbox_ok":true,"tools_ok":true,
            "tokens_ok":true,"trust_ok":true,"keeper_ok":true,"run_root_ok":true}})
}

#[test]
fn feeder_placement_records_rank_refusals_and_counts() {
    let request: Request = serde_json::from_value(json!({
        "now":1000,"class":"writer","demand":{"mem_mb":4096,"cores":1.0},
        "policy":{"loose_load":1.0},
        "hosts":[host("busy",5.5,32768),host("free",0.5,32768),host("low",0.5,2048)]
    }))
    .unwrap();
    let runs = [Run {
        host: "busy".into(),
        role: "implement".into(),
        status: "running".into(),
        ..Run::default()
    }];
    let record = evaluate(&request, Some(&runs), &super::super::Policy::default()).unwrap();
    assert_eq!(record["winner"], "free", "{record}");
    assert_eq!(record["candidates"]["free"]["rank"], 1);
    assert_eq!(record["candidates"]["busy"]["running_writers"], 1);
    assert_eq!(record["candidates"]["busy"]["load_per_core"], 5.5 / 8.0);
    assert_eq!(
        record["candidates"]["busy"]["build_free_bytes"],
        190_u64 << 30
    );
    assert!(record["candidates"]["low"]["refusal"]
        .as_str()
        .unwrap()
        .contains("need"));
    let start = json!({"decision":"spawned","run":{"host":"free","run_id":"run-first"}});
    let mut live = json!({"started":[start]});
    let mut dry = json!({"would_start":[{"decision":"would_spawn"}],"dry_run":true});
    attach(&mut live, &record);
    attach(&mut dry, &record);
    assert_eq!(
        live["started"][0]["placement"],
        dry["would_start"][0]["placement"]
    );
    let now = 100_000;
    let timestamp = |at| {
        chrono::DateTime::from_timestamp(at, 0)
            .unwrap()
            .to_rfc3339()
    };
    live["at"] = json!(timestamp(now - 86_400));
    dry["at"] = json!(timestamp(now));
    let future = json!({"at":timestamp(now+1),"started":[{"decision":"spawned",
        "run":{"run_id":"run-future","host":"free"}}]});
    let input = [live.clone(), dry, future, live]
        .map(|row| row.to_string())
        .join("\n");
    let report = report(std::io::Cursor::new(input), &KnownNames::new(), now, 24).unwrap();
    assert_eq!(report["hosts"]["free"]["count"], 1);
    assert_eq!(report["hosts"]["free"]["starts"][0]["placement"], record);
}

/// Starts that a computer recorded under its former name count under its id.
#[test]
fn a_report_reads_a_former_host_name_as_the_current_computer() {
    let at = chrono::DateTime::from_timestamp(100_000, 0)
        .unwrap()
        .to_rfc3339();
    let [_, (former, id), (other_former, other_id), _] = crate::feeder::FORMER_HOST_NAMES;
    let input = [(former, "run-a"), (id, "run-b")]
        .map(|(host, run)| {
            json!({"at":at,"dry_run":false,
                "started":[{"decision":"spawned","run":{"run_id":run,"host":host},
                    "placement":{"winner":host,
                        "candidates":{(former):{"rank":2},(other_former):{"rank":1}}}}]})
            .to_string()
        })
        .join("\n");
    let known = KnownNames::new();
    let report = report(std::io::Cursor::new(input), &known, 100_000, 1).unwrap();
    assert_eq!(report["hosts"][id]["count"], 2, "{report}");
    for start in report["hosts"][id]["starts"].as_array().unwrap() {
        assert_eq!(start["placement"]["winner"], id, "{start}");
        assert_eq!(
            start["placement"]["candidates"],
            json!({(id):{"rank":2},(other_id):{"rank":1}})
        );
    }
}

/// A renamed computer may still write its files under the former name; the freshest counts.
#[test]
fn readings_stored_under_a_former_name_are_read_for_the_computer() {
    let [_, (former, id), ..] = crate::feeder::FORMER_HOST_NAMES;
    let home = tempfile::tempdir().unwrap();
    let write = |relative: &str, text: String| {
        let file = home.path().join(relative);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    let host = json!({"id":id,"class":"worker","roles":["implement"],"aliases":[],
        "transport":"local","os":"linux","state_dir":home.path(),
        "caps":{"max_runs":1,"max_writers":1,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
        "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1,"repos":{}});
    write(
        ".config/plangraph/hosts.json",
        json!({"version":1,"self":id,"hosts":[host]}).to_string(),
    );
    let now = 100_000;
    for (name, at, memory) in [(id, now - 50, 1), (former, now - 10, 4321)] {
        let at = chrono::DateTime::from_timestamp(at, 0)
            .unwrap()
            .to_rfc3339();
        let row = json!({"host":name,"checked_at":at,"mem_available_mb":memory,
            "cargo_build":{"free_bytes":77}});
        write(
            &format!(".local/state/plangraph/host-ready/{name}.json"),
            row.to_string(),
        );
    }
    let sample = json!({"host":former,"ts":now,"cpu_load":2.0,"cores":8,"runs":0,"ready":0,
        "sessions":[],"sessions_lost":[],"top_rss":[],"reachable":true});
    write(
        &format!(".local/state/plangraph/fleet/{former}.ndjson"),
        format!("{sample}\n"),
    );
    let policy = super::super::Policy::default();
    let record = read(home.path(), &Env::new(), now, None, &policy);
    let row = &record["candidates"][id];
    assert_eq!(row["free_memory_mb"], 4321, "{record}");
    assert_eq!(row["build_free_bytes"], 77, "{record}");
    assert_eq!(row["load_per_core"], 0.25, "{record}");
}

/// The feeder reopens the production publisher's snapshot and preserves its live ranking and refusals.
#[test]
fn feeder_placement_records_rank_refusals_and_counts_from_publisher() {
    use pg_worker_core::fleet_collect::{self, Observation, Readiness};
    use std::{fs, io};

    for reverse in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let state = fleet_collect::state_path(home.path(), |_| None);
        let config = home.path().join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        let now = 100_000_u64;
        let mut ids = [
            "fixture-busy",
            "fixture-idle",
            "fixture-wrong",
            "fixture-tools",
            "fixture-missing",
        ];
        if reverse {
            ids.reverse();
        }
        let hosts = ids.map(|id| json!({
            "id":id,"aliases":[],"os":"linux","transport":if id=="fixture-busy" {"local"} else {"ssh"},
            "roles":["implement"],"state_dir":state,"session_mb":4096,
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":4096}},
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "repos":{}
        }));
        let registry = json!({"version":1,"self":"fixture-busy","hosts":hosts}).to_string();
        fs::write(config.join("hosts.json"), &registry).unwrap();
        let registry = HostRegistry::from_json_str(&registry).unwrap();

        fleet_collect::publish(&state, &registry, || now, |host| {
            let host_id = if host.id == "fixture-wrong" { "fixture-idle" } else { &host.id };
            let load = if host.id == "fixture-idle" { 1.0 } else { 3.0 };
            let placement = if host.id == "fixture-missing" {
                Value::Null
            } else {
                json!({"Ok":{"work":["/fixture/work",30_u64<<30],"build":["/fixture/ssd",30_u64<<30],
                    "ramp_mb":4096,"load_limit":0.85,"pressure_limit":20.0,"cpu_avg60":1.0,"io":2.0}})
            };
            serde_json::from_value::<Observation>(json!({
                "probe":{"host_id":host_id,"ts_ms":now*1000,"os":"linux","cpus":8,
                    "mem_total_mb":32000,"mem_available_mb":24000,"load1":load,
                    "swap_total_mb":0,"swap_free_mb":0,"psi_cpu_avg10":1.0,"psi_mem_avg10":0.0},
                "placement":placement,"runs":0,"ready":0,"running_writers":0,
                "swap_in_pages_per_s":0.0,"sessions":[],"top_rss":[]
            })).map_err(io::Error::other)
        }, |host| Ok(Readiness {
            capabilities: serde_json::from_value(json!({
                "checked_at":now,"sandbox_ok":true,"tools_ok":host.id != "fixture-tools",
                "tokens_ok":true,"trust_ok":true,"keeper_ok":true,"run_root_ok":true,
                "target_dir_ok":true,"python_ok":true
            })).unwrap(),
            work_free_bytes:Some(200_u64<<30),cargo_free_bytes:Some(200_u64<<30),
        })).unwrap();

        let record = read(
            home.path(),
            &Env::new(),
            now as i64,
            None,
            &Policy::default(),
        );
        assert_eq!(record["evaluated"], true, "{record}");
        assert_eq!(record["winner"], "fixture-idle", "{record}");
        let candidates = &record["candidates"];
        assert_eq!(candidates["fixture-idle"]["rank"], 1, "{record}");
        assert_eq!(candidates["fixture-busy"]["rank"], 2, "{record}");
        assert_eq!(
            candidates["fixture-idle"]["free_memory_mb"],
            candidates["fixture-busy"]["free_memory_mb"]
        );
        assert_eq!(candidates["fixture-idle"]["build_free_bytes"], 30_u64 << 30);
        for (id, reason) in [
            ("fixture-wrong", "identity mismatch"),
            ("fixture-tools", "tools"),
            ("fixture-missing", "live writer resources"),
        ] {
            assert!(candidates[id]["rank"].is_null());
            assert!(
                candidates[id]["refusal"].as_str().unwrap().contains(reason),
                "{record}"
            );
        }
    }
}
