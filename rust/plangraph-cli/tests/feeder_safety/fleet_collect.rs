use super::*;
use pg_worker_core::{
    admission::Capabilities,
    fleet_collect::{self as collector, Observation, Readiness, Snapshot},
    host_probe::HostProbe,
    hosts::{HostEntry, HostRegistry},
};
use std::{io, sync::mpsc, time::Duration};

/// The dry feed command uses collected readings while a later collector is blocked on a peer.
#[test]
fn dry_feed_uses_three_collected_hosts_and_refuses_unknown_readings() {
    let feeder = Feeder::new("fern");
    let state = feeder.at(".local/state/plangraph");
    let hosts = ["fern", "heather", "juniper"];
    let registry = json!({"version":1,"self":"fern","hosts":hosts.iter().map(|id| json!({
            "id":id,"aliases":[],"os":"linux",
            "transport":if *id == "fern" { "local" } else { "ssh" },
            "roles":["implement"],"state_dir":state,"repos":{},
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":4096}},"session_mb":4096,
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024}
        })).collect::<Vec<_>>()});
    feeder.write(&format!("{CONFIG}/hosts.json"), registry.to_string());
    let registry = HostRegistry::from_json_str(&registry.to_string()).unwrap();
    let at = collector::now();
    let observation = |host: &str, age: u64| {
        let load = match host {
            "fern" => 0.5,
            "heather" => 4.0,
            _ => 2.0,
        };
        Observation {
            probe: HostProbe {
                host_id: host.into(),
                os: "linux".into(),
                mem_total_mb: 64000,
                mem_available_mb: match host {
                    "fern" => 48000,
                    "juniper" => 32000,
                    _ => 24000,
                },
                swap_total_mb: 1024,
                swap_free_mb: 1024,
                cpus: 16,
                load1: Some(load),
                load5: Some(load),
                load15: None,
                psi_mem_avg10: Some(0.0),
                psi_cpu_avg10: Some(0.0),
                swap_in_pages: Some(0),
                ts_ms: (at - age) * 1000,
            },
            swap_in_pages_per_s: Some(0.0),
            disk_pct: Some(12.0),
            runs: 0,
            ready: 0,
            running_writers: Some(2),
            writer_inventory_error: None,
            sessions: Default::default(),
            oom_kill: Some(0),
            top_rss: Vec::new(),
        }
    };
    let ready = |_: &HostEntry| {
        Ok(Readiness {
            capabilities: Capabilities {
                checked_at: at,
                sandbox_ok: Some(true),
                tools_ok: Some(true),
                tokens_ok: Some(true),
                trust_ok: Some(true),
                keeper_ok: Some(true),
                run_root_ok: Some(true),
                target_dir_ok: None,
                cargo_tools_ok: None,
                python_ok: None,
            },
            work_free_bytes: Some(200 << 30),
            cargo_free_bytes: Some(190 << 30),
        })
    };
    let build = feeder.at("build-mount");
    fs::create_dir_all(build.join("plangraph/cargo-target")).unwrap();
    fs::create_dir_all(state.join("fleet")).unwrap();
    let disk_bytes = pg_worker_core::disk_runtime::disk_space(&state.join("fleet"))
        .unwrap()
        .free;
    let snapshot = |observation| {
        let mut row = serde_json::to_value(observation).unwrap();
        row["state_disk_free_bytes"] = json!(disk_bytes);
        serde_json::from_value::<Snapshot>(row).unwrap()
    };
    let tick = || {
        let output = feeder
            .feed_command()
            .env("PG_TEST_BUILD_MOUNT", &build)
            .args([FIXED_FACTS, &["--dry-run", "--record-shadow"]].concat())
            .output()
            .unwrap();
        tick_row(&output)
    };
    collector::publish(
        &state,
        &registry,
        || at,
        |host| Ok(snapshot(observation(&host.id, 0))),
        ready,
    )
    .unwrap();

    let available = |row: &Value| {
        let placement = &row["placement"];
        assert_eq!(placement["winner"], "fern", "{row}");
        for (index, (host, load)) in [("fern", 0.5), ("juniper", 2.0), ("heather", 4.0)]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                placement["candidates"][host]["load_per_core"],
                load / 16.0,
                "{row}"
            );
            assert_eq!(placement["candidates"][host]["rank"], index + 1, "{row}");
            assert_eq!(
                placement["candidates"][host]["state_disk_free_bytes"], disk_bytes,
                "{row}"
            );
            // The feeder's separate runs fixture is empty, so its fallback would report zero.
            assert_eq!(placement["candidates"][host]["running_writers"], 2, "{row}");
        }
    };
    available(&tick());

    let (started, remote) = mpsc::channel();
    let (done, release) = mpsc::channel();
    let release = std::sync::Mutex::new(release);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            collector::publish(
                &state,
                &registry,
                || at,
                |host| {
                    if host.id == "juniper" {
                        started.send(()).unwrap();
                        release
                            .lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(10))
                            .unwrap();
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "fixture peer timed out",
                        ));
                    }
                    Ok(snapshot(observation(&host.id, 0)))
                },
                ready,
            )
            .unwrap()
        });
        remote.recv_timeout(Duration::from_secs(10)).unwrap();
        let (finished, result) = mpsc::channel();
        scope.spawn(move || finished.send(tick()).unwrap());
        let result = result.recv_timeout(Duration::from_secs(5));
        done.send(()).unwrap();
        available(&result.expect("dry tick blocked on the still-active collector"));
    });
    let partial = tick();
    let candidates = &partial["placement"]["candidates"];
    assert_eq!(partial["placement"]["winner"], "fern", "{partial}");
    assert_eq!(candidates["fern"]["rank"], 1);
    assert_eq!(candidates["heather"]["rank"], 2);
    assert_eq!(candidates["juniper"]["rank"], Value::Null);
    assert_eq!(candidates["juniper"]["load_per_core"], Value::Null);
    assert_eq!(
        candidates["juniper"]["refusal"],
        "unknown: host unreachable"
    );
    assert_eq!(
        candidates["juniper"]["observation_error"],
        "fixture peer timed out"
    );
    let series = fs::read_to_string(state.join("fleet/juniper.ndjson")).unwrap();
    let last: Value = serde_json::from_str(series.lines().last().unwrap()).unwrap();
    assert_eq!(last["reachable"], false);
    for field in ["cpu_load", "mem_avail_mb", "cores", "runs", "ready"] {
        assert_eq!(last.get(field), Some(&Value::Null));
    }

    collector::publish(
        &state,
        &registry,
        || at,
        |host| {
            let mut row = observation(&host.id, if host.id == "juniper" { 121 } else { 0 });
            if host.id == "heather" {
                row.running_writers = None;
            }
            Ok(snapshot(row))
        },
        ready,
    )
    .unwrap();
    let stale = tick();
    let row = &stale["placement"]["candidates"]["juniper"];
    assert_eq!(row["rank"], Value::Null);
    assert_eq!(row["load_per_core"], Value::Null);
    assert!(row["refusal"].as_str().unwrap().ends_with("s old"), "{row}");
    assert_eq!(row["observation_error"], "unknown: reading 121 s old");
    assert!(row["state_disk_free_bytes"].is_null(), "{row}");
    let unknown = &stale["placement"]["candidates"]["heather"];
    assert_eq!(unknown["running_writers"], Value::Null);
    assert_eq!(unknown["rank"], Value::Null);
    assert_eq!(
        unknown["refusal"],
        "unknown: writer occupancy (sample did not report a count)"
    );

    let diagnostics = [
        ("heather", "invalid peer snapshot JSON at line 2, column 12"),
        (
            "juniper",
            "invalid peer snapshot schema at state_disk_free_bytes",
        ),
    ];
    collector::publish(
        &state,
        &registry,
        || at,
        |host| {
            if let Some((_, reason)) = diagnostics.iter().find(|(id, _)| *id == host.id) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, *reason));
            }
            Ok(snapshot(observation(&host.id, 0)))
        },
        ready,
    )
    .unwrap();
    let partial = tick();
    for (host, reason) in diagnostics {
        let row = &partial["placement"]["candidates"][host];
        assert_eq!(row["observation_error"], reason, "{row}");
        assert_eq!(row["refusal"], "unknown: host unreachable", "{row}");
    }
}
