use super::*;

/// Exercise a legacy seat registry with no opted-in remote and no peer evidence.
fn local_only(switch: Value, public: Option<Value>, counter: &str, reading: Value, reason: &str) {
    let fleet = Fleet::new(&["worker"]);
    let root = fleet.root.path();
    let mut hosts = json!({
        "version":1, "self":"origin", "hosts":[
            {"id":"origin", "transport":"local", "os":"linux", "roles":["implement","review"],
             "state_dir":root, "caps":{"mem_floor_mb":1},
             "warmup":{"ramp_mb":{"implement":1024,"review":512}},
             "repos":{"plangraph":{"root":root}}},
            {"id":"worker", "transport":"ssh", "repos":{"plangraph":{"root":"/fixture/worker"}}}
        ]
    });
    if !switch.is_null() {
        hosts["hosts"][1]["remote_placement"] = switch;
    }
    if let Some(public) = public {
        hosts["public_repos"] = public;
    }
    fs::write(root.join("config/plangraph/hosts.json"), hosts.to_string()).unwrap();
    fleet.host("origin", 0.0, 0, 0, Some(80 << 30));
    fs::remove_file(root.join("host-ready/origin.json")).unwrap();
    update_probe(&fleet, "origin", |probe| probe["release"] = Value::Null);
    pg_worker_core::executable_test_support::write_executable(
        root.join("pg-spawnd"),
        "#!/bin/sh\nexec cat \"$FIXTURE_FLEET/origin.json\"\n",
    );
    pg_worker_core::executable_test_support::write_executable(
        root.join("ssh"),
        "#!/bin/sh\ntouch \"$FIXTURE_FLEET/probed-remote\"\nexit 1\n",
    );
    let request = json!(["review", "origin", null,
        [null, 30000, {}, false, {"worker":{}}, {}, null], root, true, {}, false, [512, 1]]);
    let admitted = choose(&fleet, &request);
    assert_eq!(admitted[1]["host"], "origin", "{admitted}");
    update_probe(&fleet, "origin", |probe| probe[counter] = reading);
    let refused = choose(&fleet, &request);
    assert!(refused[1]["host"].is_null(), "{refused}");
    assert!(
        refused[1]["reason"].as_str().unwrap().contains(reason),
        "{refused}"
    );
    assert!(!root.join("probed-remote").exists());
}

/// Missing switches and an omitted public list keep the live local CPU check.
#[test]
fn seat_registry_local_checks_cpu_with_omitted_public_list() {
    local_only(Value::Null, None, "load1", json!(100.0), "CPU closed");
}

/// Explicitly closed switches and an empty public list keep the live local memory check.
#[test]
fn seat_registry_local_checks_memory_with_empty_public_list() {
    local_only(
        json!(false),
        Some(json!([])),
        "mem_available_mb",
        json!(1),
        "mem 1 MiB",
    );
}

/// A public repository cannot open a missing switch or bypass the local disk check.
#[test]
fn seat_registry_local_checks_disk_with_public_repository() {
    local_only(
        Value::Null,
        Some(json!(["plangraph"])),
        "work_free_bytes",
        json!(0),
        "work disk",
    );
}

/// The live command reports a broken file so only the launcher chooses compatibility admission.
#[test]
fn seat_registry_local_reports_unreadable_and_malformed_input() {
    let fleet = Fleet::new(&[]);
    let path = fleet.root.path().join("config/plangraph/hosts.json");
    let request = json!([
        "review",
        "origin",
        null,
        [null, 30000, {}, false, {}, {}, null],
        null,
        true,
        {},
        false,
        [512, 1]
    ]);
    fs::write(&path, "{").unwrap();
    let malformed = choose(&fleet, &request);
    assert!(malformed[1]["host"].is_null(), "{malformed}");
    assert!(
        malformed[1]["reason"]
            .as_str()
            .unwrap()
            .starts_with("placement_unavailable: invalid host registry JSON"),
        "{malformed}"
    );

    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let unreadable = choose(&fleet, &request);
    assert!(unreadable[1]["host"].is_null(), "{unreadable}");
    assert_eq!(
        unreadable[1]["reason"],
        "placement_unavailable: host registry could not be read"
    );
}

/// A seat arrival records a target recheck rather than another origin choice.
#[test]
fn seat_target_recheck_is_marked_in_the_journal() {
    let fleet = Fleet::new(&[]);
    fleet.host("origin", 0.0, 0, 0, Some(80 << 30));
    pg_worker_core::executable_test_support::write_executable(
        fleet.root.path().join("pg-spawnd"),
        "#!/bin/sh\nexec cat \"$FIXTURE_FLEET/origin.json\"\n",
    );
    let request = json!([
        "review",
        "origin",
        null,
        [null, 30000, {}, false, {}, {}, null],
        null,
        false,
        {},
        false,
        [1024, 1024]
    ]);
    assert_eq!(choose(&fleet, &request)[1]["host"], "origin");
    let mut command = fleet.command(&[]);
    command.env("PLANGRAPH_PLACED_HOST", "origin");
    assert_eq!(
        choose_with_command(&fleet, command, &request)[1]["host"],
        "origin"
    );
    let decisions = decisions(fleet.root.path());
    assert_eq!(decisions.len(), 2);
    assert_ne!(decisions[0]["target_recheck"], true);
    assert_eq!(decisions[1]["target_recheck"], true);
}
