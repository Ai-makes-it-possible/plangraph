use super::*;
use crate::fleet_collect::publish_checked;
use serde_json::json;
use std::{cell::Cell, fs};

/// A disposable registry entry whose file name and address can be varied independently.
fn entry(state: &Path, id: &str, transport: &str) -> Value {
    json!({
        "id": id, "aliases": [format!("{id}-alias")], "transport": transport,
        "os": "linux", "roles": ["implement"], "state_dir": state,
        "env": {}, "caps": {"max_runs":4,"max_writers":4,"max_seats":0,
            "max_sessions":1,"mem_floor_mb":1024},
        "warmup": {"warmup_s":1,"ramp_mb":{}}, "session_mb":1, "repos":{}
    })
}

/// Resolve the local host through the same validated namespace as the binary.
fn registry(hosts: &[Value]) -> HostRegistry {
    HostRegistry::from_json_str(
        &json!({"version":1, "self":"FERN-ALIAS", "hosts":hosts}).to_string(),
    )
    .unwrap()
}

/// Construct an affirmative sweep at a controlled, exact instant.
fn report(host: &str, at: DateTime<Utc>) -> Value {
    json!({
        "host":host, "ok":true, "checked_at":at.to_rfc3339(), "disk_free_gb":2,
        "cargo_build":{"free_bytes":321}, "sandbox_ok":true
    })
}

/// Machine identity of a fixture where every route leads back to this computer.
fn same_machine(_: Option<&HostEntry>) -> io::Result<String> {
    Ok("a".repeat(32))
}

/// The controller choice followed by the identity proof on a fixture whose routes reach this computer.
fn refusal(registry: &HostRegistry) -> Result<String, String> {
    let controller = controller(registry)?;
    prove_distinct(registry, controller, same_machine)?;
    Ok(controller.id.clone())
}

/// A worker-only registry reads the canonical report through its opted-in controller alias.
#[test]
fn controller_return_uses_canonical_path_and_original_evidence() {
    let state = tempfile::tempdir().unwrap();
    let home = state.path();
    let mut local = entry(home, "fern", "local");
    local["env"][CONTROLLER] = json!("CEDAR-ALIAS");
    let registry = registry(&[local, entry(home, "cedar", "ssh")]);
    let worker = registry.resolve("FERN-ALIAS").unwrap();
    let expected_path = ".local/state/plangraph/host-ready/fern.json";
    let path = home.join(expected_path);
    let now = DateTime::from_timestamp(1600, 200_000_000).unwrap();
    let checked = DateTime::from_timestamp(1400, 123_456_789).unwrap();
    let mut remote = report("fern", checked);
    let reads = Cell::new(0);
    let read = |row: &Value| {
        readiness_with(
            home,
            &registry,
            worker,
            || now,
            |controller, relative| {
                assert_eq!(controller.id, "cedar");
                assert_eq!(relative, expected_path);
                reads.set(reads.get() + 1);
                Ok(serde_json::to_vec(row).unwrap())
            },
            same_machine,
        )
    };
    let first = read(&remote).unwrap();
    assert_eq!(first.checked_at, Duration::new(1400, 123_456_789));
    assert_eq!(first.reading.capabilities.checked_at, 1400);
    assert_eq!(first.reading.work_free_bytes, Some(2 << 30));
    assert_eq!(first.reading.cargo_free_bytes, Some(321));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let stale = report("fern", DateTime::from_timestamp(1000, 100_000_000).unwrap());
    fs::write(&path, stale.to_string()).unwrap();
    assert_eq!(read(&remote).unwrap().checked_at, first.checked_at);
    assert_eq!(reads.get(), 2);

    let mut rejected = report("fern", checked);
    rejected["ok"] = json!(false);
    rejected["failures"] = json!(["disk: floor"]);
    fs::write(&path, rejected.to_string()).unwrap();
    assert_eq!(read(&remote).unwrap_err(), "failed readiness: disk: floor");
    assert_eq!(reads.get(), 2);
    fs::remove_file(path).unwrap();

    for (field, value, reason) in [
        ("host", json!("fern-alias"), "host-ready identity mismatch"),
        ("ok", json!("true"), "invalid host-ready verdict"),
        (
            "checked_at",
            json!("invalid time"),
            "invalid host-ready checked_at",
        ),
        (
            "checked_at",
            json!(stale["checked_at"]),
            "unknown: readiness 600 s old",
        ),
        (
            "checked_at",
            json!("1970-01-01T00:26:40.200000001Z"),
            "unknown: future readiness",
        ),
    ] {
        let good = std::mem::replace(&mut remote[field], value);
        assert!(
            read(&remote).unwrap_err().ends_with(reason),
            "{remote}: {reason}"
        );
        remote[field] = good;
    }
    assert!(readiness_with(
        home,
        &registry,
        worker,
        || now,
        |_, _| Ok(b"{".to_vec()),
        same_machine
    )
    .unwrap_err()
    .ends_with("invalid host-ready JSON"));
    let boundary = DateTime::from_timestamp(1600, 100_000_000).unwrap();
    let clock = Cell::new(boundary);
    let refusal = readiness_with(
        home,
        &registry,
        worker,
        || clock.get(),
        |_, _| {
            clock.set(now);
            Ok(serde_json::to_vec(&stale).unwrap())
        },
        same_machine,
    );
    assert!(refusal.unwrap_err().ends_with("readiness 600 s old"));
}

/// Require one registered, nonlocal route when readiness needs a return path.
#[test]
fn controller_refuses_missing_duplicate_self_and_unroutable_routes() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let mut local = entry(state, "fern", "local");
    let mut first = entry(state, "cedar", "ssh");
    let mut second = entry(state, "maple", "ssh");
    let choose = |hosts: &[Value]| refusal(&registry(hosts));
    assert_eq!(
        choose(&[local.clone(), first.clone()]).unwrap_err(),
        "no registered readiness controller"
    );
    first["env"]["PG_HOST_ROLES"] = json!("keeper");
    assert_eq!(choose(&[local.clone(), first.clone()]).unwrap(), "cedar");
    second["env"]["PG_HOST_ROLES"] = json!("keeper");
    assert_eq!(
        choose(&[local.clone(), first.clone(), second.clone()]).unwrap_err(),
        "ambiguous readiness controller"
    );
    local["env"][CONTROLLER] = json!("unknown-alias");
    assert_eq!(
        choose(&[local.clone(), first.clone()]).unwrap_err(),
        "no registered readiness controller"
    );
    local["env"][CONTROLLER] = json!("FERN-ALIAS");
    assert_eq!(
        choose(&[local.clone(), first.clone()]).unwrap_err(),
        "refusing self SSH"
    );

    local["env"][CONTROLLER] = json!("CEDAR-ALIAS");
    let address = std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1);
    let expanded = address.segments().map(|n| format!("{n:04x}")).join(":");
    for target in [
        "fixture@fern-alias",
        "fixture@FERN-ALIAS.example.invalid.",
        "127.0.0.1",
        "127.1",
        "[::1]",
        expanded.as_str(),
    ] {
        if target == expanded {
            local["ssh_target"] = json!(address.to_string());
        }
        first["ssh_target"] = json!(target);
        assert_eq!(
            choose(&[local.clone(), first.clone()]).unwrap_err(),
            "refusing self SSH"
        );
    }
    first["transport"] = json!("local");
    first.as_object_mut().unwrap().remove("ssh_target");
    assert_eq!(
        choose(&[local.clone(), first.clone()]).unwrap_err(),
        "no SSH route"
    );
    second["aliases"] = json!(["cedar-alias"]);
    let ambiguous = json!({"version":1, "self":"fern","hosts":[local, first, second]});
    assert!(HostRegistry::from_json_str(&ambiguous.to_string()).is_err());
}

/// Read readiness from a distinct qualified controller while preserving local-route refusals.
#[test]
fn controller_distinguishes_qualified_endpoints_with_the_same_label() {
    let state = tempfile::tempdir().unwrap();
    let home = state.path();
    let (a, c) = ("fern.site-a.example.invalid", "fern.site-c.example.invalid");
    let mut explicit = entry(home, "fern", "ssh");
    explicit["ssh_target"] = json!(a);
    explicit["aliases"] = json!(["fern-alias", c]);
    let mut aliases = entry(home, "fern", "local");
    aliases["aliases"] = json!(["fern-alias", a, c]);
    let mut peer = entry(home, "cedar", "ssh");
    peer["env"]["PG_HOST_ROLES"] = json!("keeper");
    let checked = DateTime::from_timestamp(1400, 123_456_789).unwrap();
    let now = DateTime::from_timestamp(1600, 0).unwrap();

    let mapped = |ip: std::net::Ipv4Addr| format!("[{}]", ip.to_ipv6_mapped());
    let local_address = mapped(std::net::Ipv4Addr::LOCALHOST);
    let unspecified = mapped(std::net::Ipv4Addr::UNSPECIFIED);
    for local in [explicit, aliases] {
        for (target, remote) in [
            ("fixture@FERN.site-b.example.invalid.", true),
            ("fixture@FERN.site-a.example.invalid.", false),
            ("fixture@FERN.site-c.example.invalid.", false),
            ("fern", false),
            ("fern..site-b.example.invalid.", false),
            ("FERN-ALIAS.site-b.example.invalid.", false),
            ("localhost.site-b.example.invalid.", false),
            ("cedar.localhost", false),
            ("cedar.localhost.example.invalid", true),
            ("127.0.0.1", false),
            (local_address.as_str(), false),
            (unspecified.as_str(), false),
        ] {
            peer["ssh_target"] = json!(target);
            let registry = registry(&[local.clone(), peer.clone()]);
            let result = readiness_with(
                home,
                &registry,
                registry.self_host(),
                || now,
                |controller, relative| {
                    assert!(remote, "{target} reached the controller read");
                    assert_eq!(controller.ssh_route().as_deref(), Some(target));
                    assert_eq!(relative, ".local/state/plangraph/host-ready/fern.json");
                    Ok(serde_json::to_vec(&report("fern", checked)).unwrap())
                },
                same_machine,
            );
            if remote {
                let ready = result.unwrap();
                assert_eq!(ready.checked_at, Duration::new(1400, 123_456_789));
                assert_eq!(ready.reading.work_free_bytes, Some(2 << 30));
            } else {
                assert_eq!(
                    result.unwrap_err(),
                    "local: missing host-ready report; controller: refusing self SSH",
                    "{target}"
                );
            }
        }
    }
}

/// A short local ID leaves a same-label controller target to the machine identity proof.
#[test]
fn controller_with_short_local_name_is_proven_by_machine_identity() {
    let state = tempfile::tempdir().unwrap();
    let mut local = entry(state.path(), "fern", "local");
    local["aliases"] = json!([]);
    let mut peer = entry(state.path(), "cedar", "ssh");
    peer["env"]["PG_HOST_ROLES"] = json!("keeper");
    peer["ssh_target"] = json!("fixture@FERN.site-b.example.invalid.");
    let data = json!({"version":1, "self":"fern", "hosts":[local, peer]});
    let registry = HostRegistry::from_json_str(&data.to_string()).unwrap();
    assert_eq!(controller(&registry).unwrap().id, "cedar");

    let checked = DateTime::from_timestamp(1400, 0).unwrap();
    let now = DateTime::from_timestamp(1600, 0).unwrap();
    let read = |id: &dyn Fn(Option<&HostEntry>) -> io::Result<String>| {
        readiness_with(
            state.path(),
            &registry,
            registry.self_host(),
            || now,
            |_, _| Ok(serde_json::to_vec(&report("fern", checked)).unwrap()),
            id,
        )
    };
    let distinct = |host: Option<&HostEntry>| Ok(if host.is_some() { "b" } else { "a" }.repeat(32));
    assert!(read(&distinct).is_ok());
    assert_eq!(
        read(&same_machine).unwrap_err(),
        "local: missing host-ready report; controller: refusing self SSH"
    );
    let unreadable = |host: Option<&HostEntry>| match host {
        None => Ok("a".repeat(32)),
        Some(_) => Err(io::Error::other("no route")),
    };
    assert_eq!(
        read(&unreadable).unwrap_err(),
        "local: missing host-ready report; controller: controller identity unproven: controller machine id: no route"
    );
    let local_unreadable = |host: Option<&HostEntry>| match host {
        None => Err(io::Error::other("missing")),
        Some(_) => Ok("b".repeat(32)),
    };
    assert!(read(&local_unreadable)
        .unwrap_err()
        .ends_with("local machine id: missing"));
}

#[path = "route_wsl_tests.rs"]
mod wsl;

/// Recheck after history sync and directly before request rename, preserving fresh evidence.
#[test]
fn publication_retains_precision_and_refuses_expiry_during_writes() {
    for phase in ["fresh", "history", "request sync"] {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        let history = state.join("fleet/fern.ndjson");
        let request = state.join("placement-shadow/implement.json");
        let registry = registry(&[entry(state, "fern", "local")]);
        let initial = Duration::new(1600, 50_000_000);
        let expired = Duration::new(1600, 900_000_000);
        let crossed = Cell::new(false);
        let clock = || {
            if (phase == "history" && history.is_file())
                || (phase == "request sync" && crate::run::record_io::synced(&request))
            {
                crossed.set(true);
            }
            if crossed.get() {
                expired
            } else {
                initial
            }
        };
        let checked = DateTime::from_timestamp(1000, 100_000_000).unwrap();
        let parsed_at = DateTime::from_timestamp(1600, 50_000_000).unwrap();
        let snapshot = json!({"probe":{"host_id":"fern","os":"linux","mem_total_mb":10,
            "mem_available_mb":8,"swap_total_mb":0,"swap_free_mb":0,"cpus":1,"ts_ms":1600000},
            "runs":1,"ready":0,"running_writers":1,"sessions":[],"top_rss":[],
            "state_disk_free_bytes":100});
        publish_checked(
            state,
            &registry,
            clock,
            |_| Ok(serde_json::from_value::<Snapshot>(snapshot.clone()).unwrap()),
            |host| {
                parse_ready(&report("fern", checked), host, parsed_at)
                    .map_err(|err| err.to_string())
            },
        )
        .unwrap();
        let persisted = read_json(&request).unwrap();
        let row = &persisted["hosts"][0];
        assert_eq!(row["host"], "fern");
        assert_eq!(row["ts"], 1600);
        assert_eq!(row["mem_available_mb"], 8);
        assert_eq!(crossed.get(), phase != "fresh");
        if phase == "fresh" {
            assert_eq!(row["capabilities"]["checked_at"], 1000);
            assert_eq!(row["capabilities"]["checked_at_subsec_nanos"], 100_000_000);
            assert_eq!(row["state_disk_free_bytes"], 100);
            assert_eq!(row["work_free_bytes"], 2_u64 << 30);
            assert_eq!(row["cargo_free_bytes"], 321);
        } else {
            for field in [
                "capabilities",
                "state_disk_free_bytes",
                "work_free_bytes",
                "cargo_free_bytes",
            ] {
                assert!(row[field].is_null(), "{phase}: {row}");
            }
            assert_eq!(row["readiness_refusal"], "unknown: readiness 601 s old");
        }
    }
}

/// A snapshot that is fresh when collected but older than the limit by publication is withheld.
#[test]
fn publication_refuses_a_snapshot_that_expires_during_writes() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let history = state.join("fleet/fern.ndjson");
    let request = state.join("placement-shadow/implement.json");
    let registry = registry(&[entry(state, "fern", "local")]);
    let crossed = Cell::new(false);
    let clock = || {
        if history.is_file() {
            crossed.set(true);
        }
        Duration::new(if crossed.get() { 1722 } else { 1600 }, 0)
    };
    let checked = DateTime::from_timestamp(1500, 0).unwrap();
    let parsed_at = DateTime::from_timestamp(1600, 0).unwrap();
    let snapshot = json!({"probe":{"host_id":"fern","os":"linux","mem_total_mb":10,
        "mem_available_mb":8,"swap_total_mb":0,"swap_free_mb":0,"cpus":1,"ts_ms":1600000},
        "runs":1,"ready":0,"running_writers":1,"sessions":[],"top_rss":[],
        "state_disk_free_bytes":100});
    publish_checked(
        state,
        &registry,
        clock,
        |_| Ok(serde_json::from_value::<Snapshot>(snapshot.clone()).unwrap()),
        |host| {
            parse_ready(&report("fern", checked), host, parsed_at).map_err(|err| err.to_string())
        },
    )
    .unwrap();
    assert!(crossed.get());
    let persisted = read_json(&request).unwrap();
    let row = &persisted["hosts"][0];
    assert_eq!(row["ts"], 1600);
    assert_eq!(row["observation_error"], "unknown: reading 122 s old");
    for field in [
        "mem_available_mb",
        "running_writers",
        "capabilities",
        "state_disk_free_bytes",
        "work_free_bytes",
    ] {
        assert!(row[field].is_null(), "{field}: {row}");
    }
}

/// Keep the diagnostic on the disk field when a valid JSON number exceeds its range.
#[test]
fn out_of_range_disk_is_a_schema_error() {
    let bytes = br#"{"probe":{"host_id":"fern","os":"linux","mem_total_mb":1,
        "mem_available_mb":1,"swap_total_mb":0,"swap_free_mb":0,"cpus":1,"ts_ms":1000},
        "runs":0,"ready":0,"sessions":[],"top_rss":[],"state_disk_free_bytes":1e400}"#;
    assert_eq!(
        parse_snapshot(bytes).unwrap_err().to_string(),
        "invalid peer snapshot schema at state_disk_free_bytes"
    );
}

/// Fractional readiness must expire between validation and publication in the same second.
#[test]
fn publisher_refuses_same_second_expiry() {
    use serde_json::json;
    let state = tempfile::tempdir().unwrap();
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"fern","hosts":[{
            "id":"fern","aliases":[],"os":"linux","transport":"local","roles":["implement"],
            "state_dir":state.path(),"warmup":{"warmup_s":1,"ramp_mb":{}},
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "session_mb":1,"repos":{}
        }]})
        .to_string(),
    )
    .unwrap();
    let validated = DateTime::from_timestamp(1600, 50_000_000).unwrap();
    let published = Duration::new(1600, 900_000_000);
    let checked = DateTime::from_timestamp(1000, 100_000_000).unwrap();
    let report =
        json!({"host":"fern","ok":true,"checked_at":checked.to_rfc3339(),"disk_free_gb":2});
    let snapshot = json!({"probe":{"host_id":"fern","os":"linux","mem_total_mb":1,
        "mem_available_mb":1,"swap_total_mb":0,"swap_free_mb":0,"cpus":1,"ts_ms":1600000},
        "runs":0,"ready":0,"sessions":[],"top_rss":[],"state_disk_free_bytes":100});
    publish_checked(
        state.path(),
        &registry,
        || published,
        |_| Ok(serde_json::from_value::<Snapshot>(snapshot.clone()).unwrap()),
        |host| parse_ready(&report, host, validated).map_err(|error| error.to_string()),
    )
    .unwrap();
    let request = read_json(&state.path().join("placement-shadow/implement.json")).unwrap();
    let published_host = &request["hosts"][0];
    assert!(
        published_host["state_disk_free_bytes"].is_null(),
        "{request}"
    );
    assert!(published_host["work_free_bytes"].is_null(), "{request}");
}
