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
    let [_, (former, _), (other_former, _), _] = crate::feeder::FORMER_HOST_NAMES;
    let input = [(former, "run-a"), ("dell-build", "run-b")]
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
    assert_eq!(report["hosts"]["dell-build"]["count"], 2, "{report}");
    for start in report["hosts"]["dell-build"]["starts"].as_array().unwrap() {
        assert_eq!(start["placement"]["winner"], "dell-build", "{start}");
        assert_eq!(
            start["placement"]["candidates"],
            json!({"dell-build":{"rank":2},"ws-build":{"rank":1}})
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
