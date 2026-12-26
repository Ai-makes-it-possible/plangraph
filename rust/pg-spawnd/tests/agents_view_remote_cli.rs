//! The real command against another host, and against a host configuration it cannot use.
#![cfg(target_os = "linux")]
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn put(home: &Path, path: &str, value: Value) {
    let path = home.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value.to_string()).unwrap();
}

fn run(home: &Path, path: &str, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .arg("agents-view")
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("HOSTNAME", "here")
        .env("PATH", path)
        .env("PLANGRAPH_SPAWN_STATE", home.join("state"))
        .env("PLANGRAPH_OVERFLOW_HOSTS", home.join("overflow.json"))
        .env("PLANGRAPH_SCRUB_WORDS", home.join("words.txt"))
        .env("PLANGRAPH_AGENTS_PROC", home)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let bytes = if args.contains(&"--write") {
        let journal = std::str::from_utf8(&output.stdout).unwrap();
        assert!(journal.starts_with("agents-view:") && journal.lines().count() == 1);
        fs::read(home.join(".local/state/plangraph/agents-view.json")).unwrap()
    } else {
        output.stdout
    };
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn a_configured_state_dir_of_a_remote_host_is_the_one_read_there() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    put(
        path,
        "far's state/runs/run-far/record.json",
        json!({"run_id":"run-far","status":"running"}),
    );
    put(
        path,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":path,
            "state_dir":path.join("far's state")}}}),
    );
    // The stand-in for ssh runs the remote command line here.
    let bin = path.join("bin");
    fs::create_dir(&bin).unwrap();
    write_ready_script(
        &bin,
        "ssh",
        "#!/bin/sh\nfor last; do :; done\nexec /bin/sh -c \"$last\"\n",
    );
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_pg-spawnd"), bin.join("pg-spawnd")).unwrap();
    let search = format!("{}:/usr/bin:/bin", bin.display());
    let data = run(path, &search, &["--json"]);
    let far = &data["hosts"][1];
    assert_eq!(far["readable"], true, "{far}");
    assert_eq!(far["agents"][0]["name"], "run-far", "{far}");
}

#[test]
fn a_broken_host_configuration_keeps_the_hosts_of_the_last_file_and_is_named() {
    let recent = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now())
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    for (config, reason) in [
        ("{", "invalid"),
        ("[1]", "invalid"),
        ("{\"hosts\":[]}", "invalid"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let path = home.path();
        fs::write(path.join("words.txt"), "# none\n").unwrap();
        fs::write(path.join("overflow.json"), config).unwrap();
        put(
            path,
            ".local/state/plangraph/agents-view.json",
            json!({"hosts":[
                {"host":"here","readable":true,"collected_at":recent,"agents":[]},
                {"host":"far","readable":true,"collected_at":recent,
                    "agents":[{"name":"remote-worker","item":"proj:OTHER","state":"running"}]},
                {"host":"other","readable":false,"reason":"timeout","collected_at":null,
                    "agents":[]},
                "not an object"]}),
        );
        let failed = json!([{"source":"host-config","reason":reason}]);
        // Twice: the second collection starts from the file the first one wrote.
        for flags in [
            &["--json", "--write"][..],
            &["--json", "--write"],
            &["--json", "--write", "--local"],
            &["--publish"],
        ] {
            let data = run(path, "/nonexistent", flags);
            let hosts = data["hosts"].as_array().unwrap();
            let names: Vec<_> = hosts.iter().map(|host| &host["host"]).collect();
            assert_eq!(names, ["here", "far", "other"], "{config} {flags:?}");
            for host in &hosts[1..] {
                assert_eq!(host["readable"], false);
                assert_eq!(host["stale"], true, "{config} {flags:?}");
                assert_eq!(host["failed_sources"], failed, "{config} {flags:?}");
            }
            assert_eq!(hosts[1]["collected_at"], recent);
            assert_eq!(hosts[1]["agents"][0]["name"], "remote-worker");
            assert_eq!(hosts[1]["agents"][0]["stale"], true);
        }
    }
}

#[test]
fn a_broken_host_configuration_without_an_earlier_file_is_still_named() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    fs::create_dir(path.join("overflow.json")).unwrap();
    let data = run(path, "/nonexistent", &["--json"]);
    assert_eq!(data["hosts"][1]["host"], "unknown");
    assert_eq!(
        data["hosts"][1]["failed_sources"],
        json!([{"source":"host-config","reason":"unreadable"}])
    );
}

#[test]
fn a_missing_host_configuration_keeps_the_hosts_the_last_file_names() {
    let recent = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now())
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    put(
        path,
        ".local/state/plangraph/agents-view.json",
        json!({"hosts":[
            {"host":"here","readable":true,"collected_at":recent,"agents":[]},
            {"host":"far","readable":true,"collected_at":recent,
                "agents":[{"name":"remote-worker","state":"running"}]}]}),
    );
    // A run that neither collects nor writes does not look at the configuration.
    let own = run(path, "/nonexistent", &["--json", "--local"]);
    assert_eq!(own["hosts"].as_array().unwrap().len(), 1);
    for flags in [
        &["--json", "--write"][..],
        &["--json", "--write"],
        &["--json", "--write", "--local"],
        &["--publish"],
    ] {
        let data = run(path, "/nonexistent", flags);
        assert_eq!(data["hosts"].as_array().unwrap().len(), 2, "{flags:?}");
        let far = &data["hosts"][1];
        assert_eq!(far["host"], "far");
        assert_eq!(far["readable"], false);
        assert_eq!(far["stale"], true, "{flags:?}");
        assert_eq!(far["collected_at"], recent);
        assert_eq!(far["agents"][0]["name"], "remote-worker");
        assert_eq!(
            far["failed_sources"],
            json!([{"source":"host-config","reason":"missing"}])
        );
    }
}

#[test]
fn without_an_earlier_host_a_missing_configuration_means_no_other_hosts() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    // First without any file, then from the file this run wrote.
    for _ in 0..2 {
        let data = run(path, "/nonexistent", &["--json", "--write"]);
        assert_eq!(data["hosts"].as_array().unwrap().len(), 1);
    }
}

/// A registry in which this computer is `atlas`, also known as `atlas-box`.
fn registry() -> Value {
    let host = |id: &str, aliases: Value| {
        json!({"id":id,"class":"workstation","aliases":aliases,"transport":"local","os":"linux",
            "state_dir":"","caps":{"max_runs":0,"max_writers":0,"max_seats":0,"max_sessions":0,
            "mem_floor_mb":0},"warmup":{"warmup_s":0,"ramp_mb":{}},"session_mb":0,"roles":[],
            "repos":{}})
    };
    json!({"version":1,"self":"atlas",
        "hosts":[host("atlas", json!(["atlas-box"])),host("cedar", json!([]))]})
}

fn listed_names(data: &Value) -> Vec<&str> {
    data["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|host| host["host"].as_str().unwrap())
        .collect()
}

/// A hosts file that also names this computer in every way it can be named.
fn hosts_file_naming_this_computer(names: &[&str]) -> Value {
    let mut hosts = serde_json::Map::new();
    for name in names.iter().chain(&["cedar"]) {
        hosts.insert(
            (*name).to_owned(),
            json!({"ssh":"far.invalid","spawner_src":"/x"}),
        );
    }
    json!({ "hosts": hosts })
}

#[test]
fn this_computer_is_listed_once_under_its_saved_name() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    put(path, "hosts.json", registry());
    put(
        path,
        "state/runs/run-one/record.json",
        json!({"run_id":"run-one","status":"running"}),
    );
    put(
        path,
        "overflow.json",
        hosts_file_naming_this_computer(&["atlas", "Atlas-Box", "here"]),
    );
    for flags in [&["--json"][..], &["--json", "--write", "--local"]] {
        let data = run(path, "/nonexistent", flags);
        assert_eq!(listed_names(&data), ["atlas", "cedar"], "{flags:?}");
        assert_eq!(data["hosts"][0]["agents"][0]["host"], "atlas");
    }
}

#[test]
fn without_a_usable_registry_this_computer_keeps_its_host_name() {
    let mut unnamed = registry();
    unnamed.as_object_mut().unwrap().remove("self");
    for registry in [None, Some("{".to_owned()), Some(unnamed.to_string())] {
        let home = tempfile::tempdir().unwrap();
        let path = home.path();
        fs::write(path.join("words.txt"), "# none\n").unwrap();
        if let Some(registry) = &registry {
            fs::write(path.join("hosts.json"), registry).unwrap();
        }
        put(
            path,
            "overflow.json",
            hosts_file_naming_this_computer(&["here"]),
        );
        let data = run(path, "/nonexistent", &["--json"]);
        assert_eq!(listed_names(&data), ["here", "cedar"], "{registry:?}");
    }
}

#[test]
fn rows_under_the_old_local_name_do_not_come_back_as_a_second_host() {
    let row = |name: &str| json!([{"name":name,"state":"running"}]);
    let seen = "2026-01-01T00:00:00Z";
    // A usable hosts file, a broken one and none at all.
    for config in [
        Some(hosts_file_naming_this_computer(&["here", "atlas"]).to_string()),
        Some("{".to_owned()),
        None,
    ] {
        let home = tempfile::tempdir().unwrap();
        let path = home.path();
        fs::write(path.join("words.txt"), "# none\n").unwrap();
        put(path, "hosts.json", registry());
        // A readable source: this computer's rows are the ones it has now.
        fs::create_dir_all(path.join("state/runs")).unwrap();
        if let Some(config) = &config {
            fs::write(path.join("overflow.json"), config).unwrap();
        }
        // Written under the host name, with the saved name once listed as another host.
        put(
            path,
            ".local/state/plangraph/agents-view.json",
            json!({"hosts":[
                {"host":"here","readable":true,"collected_at":seen,"agents":row("old-local")},
                {"host":"atlas","readable":true,"collected_at":seen,"agents":row("old-twin")},
                {"host":"cedar","readable":true,"collected_at":seen,"agents":row("remote")}]}),
        );
        for flags in [
            &["--json", "--write"][..],
            &["--json", "--write"],
            &["--publish"],
        ] {
            let data = run(path, "/nonexistent", flags);
            assert_eq!(listed_names(&data), ["atlas", "cedar"], "{config:?}");
            assert_eq!(data["hosts"][0]["agents"], json!([]), "{config:?}");
        }
    }
}
