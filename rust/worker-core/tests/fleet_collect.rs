use pg_worker_core::{
    admission::{self, RunClass},
    fleet_collect::{self, Readiness},
    fleet_series::{self, Sample, HISTORY_SAMPLES},
    hosts::HostRegistry,
};
use serde_json::json;

#[path = "fleet_collect/fixtures.rs"]
mod fixtures;
use fixtures::observed;

/// A Linux writer host entry for a local command or a simulated peer.
fn writer_host(state: &std::path::Path, id: &str, transport: &str) -> serde_json::Value {
    json!({"id":id,"aliases":[],"os":"linux","transport":transport,"roles":["implement"],
        "state_dir":state,"warmup":{"warmup_s":1,"ramp_mb":{"implement":4096}},
        "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
        "session_mb":4096,"repos":{}})
}

/// One collector pass publishes both projections from one reading and uses the history bound.
#[test]
fn publishes_one_observation_to_bounded_private_history_and_shadow() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path().join("fleet");
    std::fs::create_dir(&dir).unwrap();
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"fern","hosts":[writer_host(state.path(), "fern", "local")]})
            .to_string(),
    )
    .unwrap();
    let path = dir.join("fern.ndjson");
    let history = (1..=HISTORY_SAMPLES)
        .map(|minute| {
            serde_json::to_string(&Sample {
                host: "fern".into(),
                ts: minute as u64 * 60,
                reachable: true,
                ..Sample::default()
            })
            .unwrap()
                + "\n"
        })
        .collect::<String>();
    std::fs::write(&path, history).unwrap();
    let now = (HISTORY_SAMPLES as u64 + 1) * 60;
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let ready = |_: &pg_worker_core::hosts::HostEntry| {
        Ok(Readiness {
            capabilities: serde_json::from_value(json!({"checked_at":now - 540,
                "sandbox_ok":true,"tools_ok":true,"tokens_ok":true,"trust_ok":true,
                "keeper_ok":true,"run_root_ok":true}))
            .unwrap(),
            work_free_bytes: Some(200 << 30),
            cargo_free_bytes: None,
        })
    };
    fleet_collect::publish(
        state.path(),
        &registry,
        || now,
        |host| {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(observed(&host.id, now))
        },
        ready,
    )
    .unwrap();
    assert_eq!(calls.into_inner(), 1);
    let rows = fleet_series::read(&path).unwrap();
    assert_eq!(rows.len(), HISTORY_SAMPLES);
    assert_eq!(rows[0].ts, 120);
    let row = rows.last().unwrap();
    assert_eq!(row.ts, now);
    fleet_collect::publish(
        state.path(),
        &registry,
        || now + 1,
        |host| Ok(observed(&host.id, now + 1)),
        ready,
    )
    .unwrap();
    let retry_history = fleet_series::read(&path).unwrap();
    assert_eq!(retry_history.len(), HISTORY_SAMPLES);
    assert_eq!(retry_history.last().unwrap().ts, now);
    let request =
        admission::shadow::read(state.path(), "implement", now + 1, || Ok(registry.clone()))
            .unwrap()
            .unwrap();
    assert_eq!(request.class, RunClass::Writer);
    let reading = &request.hosts[0];
    assert_eq!(row.ts + 1, reading.ts);
    assert_eq!(row.cpu_load, reading.load1);
    assert_eq!(row.cores, reading.cpus.unwrap());
    assert_eq!(row.mem_avail_mb, reading.mem_available_mb);
    assert_eq!(row.psi_mem_avg10, reading.psi_mem_avg10);
    assert_eq!(row.swap_used_mb, reading.swap_used_mb);
    assert_eq!(row.sessions, ["example-session".to_owned()].into());
    assert!(reading.placement_open);
    let request_at = |time| {
        admission::shadow::read(state.path(), "implement", time, || Ok(registry.clone()))
            .unwrap()
            .unwrap()
    };
    assert_eq!(
        admission::decide(&request_at(now + 60))
            .unwrap()
            .host
            .as_deref(),
        Some("fern")
    );
    assert_eq!(
        admission::decide(&request_at(now + 61)).unwrap().refusals[0].reason,
        "unknown: readiness 601 s old"
    );
    for places in [0, 1] {
        let mut registry = registry.clone();
        registry.hosts[0].writer_places = Some(places);
        let closed = admission::shadow::read(state.path(), "implement", now + 1, || Ok(registry))
            .unwrap()
            .unwrap();
        assert!(!closed.hosts[0].placement_open, "writer limit {places}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for file in [path, state.path().join("placement-shadow/implement.json")] {
            assert_eq!(
                std::fs::metadata(file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}

/// A peer that names itself by an alias the registry lists is that peer, not another computer.
#[test]
fn a_peer_reading_under_a_registered_alias_is_collected() {
    let state = tempfile::tempdir().unwrap();
    let mut peer = writer_host(state.path(), "heather", "ssh");
    peer["aliases"] = json!(["heath"]);
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"fern",
        "hosts":[writer_host(state.path(), "fern", "local"),peer]})
        .to_string(),
    )
    .unwrap();
    fleet_collect::publish(
        state.path(),
        &registry,
        || 1000,
        |host| {
            Ok(observed(
                if host.id == "heather" {
                    "heath"
                } else {
                    &host.id
                },
                1000,
            ))
        },
        |_| Err("fixture has no readiness".into()),
    )
    .unwrap();
    let rows = fleet_series::read(&state.path().join("fleet/heather.ndjson")).unwrap();
    assert!(rows[0].reachable, "{rows:?}");
    let other = |name: &str| {
        fleet_collect::publish(
            state.path(),
            &registry,
            || 1000,
            |host| {
                Ok(observed(
                    if host.id == "heather" { name } else { &host.id },
                    1000,
                ))
            },
            |_| Err("fixture has no readiness".into()),
        )
        .unwrap();
        fleet_series::read(&state.path().join("fleet/heather.ndjson")).unwrap()
    };
    // Another computer's name is still refused.
    assert!(!other("fern").last().unwrap().reachable);
}

/// A corrupt history gets reported after the other histories and placement file are published.
#[test]
fn broken_history_does_not_interrupt_the_round() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path().join("fleet");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("fern.ndjson"), "broken history\n").unwrap();
    let host = |id, transport| writer_host(state.path(), id, transport);
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"fern",
        "hosts":[host("fern","local"),host("heather","ssh")]})
        .to_string(),
    )
    .unwrap();
    let error = fleet_collect::publish(
        state.path(),
        &registry,
        || 1000,
        |host| {
            let mut row = observed(&host.id, 1000);
            if host.id == "heather" {
                row.running_writers = None;
                row.writer_inventory_error =
                    Some("runs/run-invalid/record.json unreadable or invalid".into());
            }
            Ok(row)
        },
        |_| Err("fixture has no readiness".into()),
    )
    .unwrap_err();
    assert!(error.to_string().contains("fern history"), "{error}");
    assert!(fleet_series::read(&dir.join("heather.ndjson")).unwrap()[0].reachable);
    let request = admission::shadow::read(state.path(), "implement", 1000, || Ok(registry))
        .unwrap()
        .unwrap();
    assert_eq!(request.hosts.len(), 2);
    assert!(!request.hosts[1].placement_open);
    let choice = admission::decide(&request).unwrap();
    assert_eq!(
        choice.refusals[1].reason,
        "unknown: writer occupancy (runs/run-invalid/record.json unreadable or invalid)"
    );
}

/// Run the installed entry point with one WSL peer reply and one blocked SSH read.
#[cfg(target_os = "linux")]
#[test]
fn sample_command_uses_registry_wsl_hop_and_bounds_a_slow_read() {
    use std::{fs, process::Command};
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    let bin = home.path().join("bin");
    let state = home.path().join("state");
    let at = fleet_collect::now();
    for dir in [&config, &bin, &state] {
        fs::create_dir_all(dir).unwrap();
    }
    let host = |id, transport| writer_host(&state, id, transport);
    let mut wsl = host("heather", "ssh");
    wsl["wsl_distro"] = json!("Fixture");
    wsl["ssh_target"] = json!("heather");
    let peer_path = home.path().join("peer-state/fleet/local.json");
    wsl["state_dir"] = json!(home.path().join("peer-state"));
    wsl["aliases"] = json!(["return-alias"]);
    wsl["warmup"]["ramp_mb"]["implement"] = json!(8192);
    let mut local = host("fern", "local");
    local["aliases"] = json!(["fern-box"]);
    local["writer_places"] = json!(1);
    local["env"] = json!({"PG_FLEET_READY_CONTROLLER":"RETURN-ALIAS"});
    fs::write(
        config.join("hosts.json"),
        json!({"version":1,"self":"fern",
        "hosts":[local,wsl,host("juniper","ssh")]})
        .to_string(),
    )
    .unwrap();
    let ready_dir = home.path().join(".local/state/plangraph/host-ready");
    fs::create_dir_all(&ready_dir).unwrap();
    let checked_at = chrono::DateTime::from_timestamp(at as i64 - 130, 123_000_000).unwrap();
    let report = |host, ok, failures| {
        json!({"host":host,"ok":ok,"checked_at":checked_at.to_rfc3339(),"reachable":true,
            "failures":failures,"sandbox_ok":true,"tools_ok":true,"tokens_ok":true,
            "trust_ok":true,"keeper_ok":true,"run_root_ok":true,"disk_free_gb":300,
            "cargo_build":{"free_bytes":200_u64 << 30}})
    };
    fs::write(
        ready_dir.join("fern.json"),
        report("fern", true, json!([])).to_string(),
    )
    .unwrap();
    fs::write(
        ready_dir.join("heather.json"),
        report("juniper", true, json!([])).to_string(),
    )
    .unwrap();
    let controller_report = home
        .path()
        .join("guest/.local/state/plangraph/host-ready/heather.json");
    fs::create_dir_all(controller_report.parent().unwrap()).unwrap();
    fs::write(
        &controller_report,
        report(
            "heather",
            false,
            json!(["disk.mount: floor", "doctor: failed"]),
        )
        .to_string(),
    )
    .unwrap();
    for (id, status, session) in [
        ("run-writer", "running", Some("active-session")),
        ("run-queued", "queued", None),
    ] {
        let dir = state.join("runs").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("record.json"),
            json!({"run_id":id,"host":"Fern-BOX",
            "role":if status == "running" { "implement" } else { "review" },
            "status":status,"session_id":session})
            .to_string(),
        )
        .unwrap();
    }
    let legacy_peer = serde_json::to_value(observed("heather", at)).unwrap();
    let mut peer_with_disk = legacy_peer.clone();
    peer_with_disk["state_disk_free_bytes"] = json!(125_u64 << 30);
    fs::create_dir_all(peer_path.parent().unwrap()).unwrap();
    fs::write(&peer_path, peer_with_disk.to_string()).unwrap();
    fixtures::fake_fleet_ssh(&bin);
    let sample = |transport: &str| {
        Command::new(env!("CARGO_BIN_EXE_pg-fleet-series"))
            .env_clear()
            .env("HOME", home.path())
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("PATH", &bin)
            .env("FIXTURE_TRANSPORT", transport)
            .arg("sample")
            .output()
            .unwrap()
    };
    let reply = sample("wsl");
    assert!(reply.status.success(), "{reply:?}");
    let output = String::from_utf8(reply.stdout).unwrap();
    let lines: Vec<serde_json::Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 3, "{output}");
    assert_eq!(lines[0]["host"], "fern");
    assert_eq!(lines[0]["collected"], true, "{output}");
    assert_eq!(lines[0]["runs"], 1);
    assert_eq!(lines[0]["ready"], 1);
    assert_eq!(lines[0]["running_writers"], 1);
    assert_eq!(lines[0]["readiness_at"], checked_at.timestamp());
    let local: fleet_collect::Observation =
        serde_json::from_slice(&fs::read(state.join("fleet/local.json")).unwrap()).unwrap();
    assert_eq!((local.runs, local.ready), (1, 1));
    assert_eq!(local.running_writers, Some(1));
    assert_eq!(local.sessions, ["active-session".to_owned()].into());
    let history = fleet_series::read(&state.join("fleet/fern.ndjson")).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!((history[0].runs, history[0].ready), (1, 1));
    assert_eq!(lines[1]["host"], "heather");
    assert_eq!(lines[1]["collected"], true);
    assert_eq!(lines[2]["host"], "juniper");
    assert_eq!(lines[2]["reason"], "command timed out");
    let request: serde_json::Value =
        serde_json::from_slice(&fs::read(state.join("placement-shadow/implement.json")).unwrap())
            .unwrap();
    assert_eq!(request["demand"]["mem_mb"], 8192);
    assert_eq!(request["hosts"][0]["placement_open"], false);
    assert_eq!(request["hosts"][0]["running_writers"], 1);
    assert_eq!(request["hosts"][1]["running_writers"], 1);
    assert_eq!(request["hosts"][0]["work_free_bytes"], 300_u64 << 30);
    assert_eq!(
        request["hosts"][1]["work_free_bytes"],
        serde_json::Value::Null
    );
    fixtures::assert_disk_observations(&state, &request, &local);
    let peer_load = request["hosts"][1]["load1"].as_f64();
    let choice = admission::decide(&serde_json::from_value(request).unwrap()).unwrap();
    assert!(
        choice.refusals.iter().any(|r| r.host == "heather"
            && r.reason.contains("disk.mount: floor")
            && r.reason.contains("doctor: failed")),
        "{choice:?}"
    );
    let row = fleet_series::read(&state.join("fleet/heather.ndjson"))
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(row.ts, at);
    assert_eq!(row.ts, lines[1]["reading_at"].as_u64().unwrap());
    assert_eq!(row.cpu_load, Some(2.0));
    assert_eq!(row.cpu_load, peer_load);
    let down = fleet_series::read(&state.join("fleet/juniper.ndjson"))
        .unwrap()
        .pop()
        .unwrap();
    assert!(!down.reachable);

    let mut registry: serde_json::Value =
        serde_json::from_slice(&fs::read(config.join("hosts.json")).unwrap()).unwrap();
    registry["hosts"].as_array_mut().unwrap().truncate(2);
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    fixtures::assert_controller_destination_timeout(&controller_report, &sample, "wsl");
    registry["hosts"][1]
        .as_object_mut()
        .unwrap()
        .remove("wsl_distro");
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    fs::write(&controller_report, "").unwrap();
    fixtures::assert_controller_destination_timeout(&controller_report, &sample, "posix");
    fs::write(
        &controller_report,
        report("heather", false, json!(["doctor: failed"])).to_string(),
    )
    .unwrap();
    let posix = sample("posix");
    assert!(posix.status.success(), "{posix:?}");
    let stdout = String::from_utf8(posix.stdout).unwrap();
    let peer: serde_json::Value = serde_json::from_str(stdout.lines().nth(1).unwrap()).unwrap();
    assert_eq!(peer["collected"], true, "{peer}");
    let refusal = peer["readiness_refusal"].as_str().unwrap();
    assert!(refusal.contains("doctor: failed"), "{refusal}");

    fs::write(
        &controller_report,
        report("heather", true, json!([])).to_string(),
    )
    .unwrap();
    let peer_reading = || {
        let reply = sample("posix");
        assert!(reply.status.success(), "{reply:?}");
        let request: serde_json::Value = serde_json::from_slice(
            &fs::read(state.join("placement-shadow/implement.json")).unwrap(),
        )
        .unwrap();
        request["hosts"][1].clone()
    };
    let healthy = peer_reading();
    fixtures::assert_controller_projection(&healthy, checked_at);
    fixtures::assert_chooser_selects_peer(&state);
    fs::write(&peer_path, legacy_peer.to_string()).unwrap();
    let legacy = peer_reading();
    assert!(legacy["state_disk_free_bytes"].is_null());
    assert_eq!(legacy["work_free_bytes"], healthy["work_free_bytes"]);
    assert_eq!(legacy["mem_available_mb"], healthy["mem_available_mb"]);
    fixtures::assert_blocked_peer_snapshot(&peer_path, &sample);
    fs::write(&peer_path, legacy_peer.to_string()).unwrap();
    fixtures::assert_stale_snapshot(&peer_path, at, &peer_reading);
    fixtures::assert_peer_diagnostics(&peer_path, &legacy_peer, peer_reading);
    // A local publication failure still writes the outage and is visible to systemd.
    registry["hosts"].as_array_mut().unwrap().truncate(1);
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    fs::remove_file(state.join("fleet/local.json")).unwrap();
    fs::create_dir(state.join("fleet/local.json")).unwrap();
    let failed = sample("posix");
    assert!(!failed.status.success(), "{failed:?}");
    let outage: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(outage["collected"], false);
    let history = fleet_series::read(&state.join("fleet/fern.ndjson")).unwrap();
    assert!(!history.last().unwrap().reachable);
}
