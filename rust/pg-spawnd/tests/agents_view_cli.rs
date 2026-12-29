//! The published inventory of the real command, held against the shared schema.
#![cfg(target_os = "linux")]
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn put(home: &Path, path: &str, value: Value) {
    let path = home.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value.to_string()).unwrap();
}

fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

fn listed<'a>(schema: &'a Value, lists: &[&str]) -> Vec<&'a str> {
    let mut all: Vec<_> = lists
        .iter()
        .flat_map(|list| schema[list].as_array().unwrap())
        .map(|value| value.as_str().unwrap())
        .collect();
    all.sort_unstable();
    all
}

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

/// One persisted registry reading under the name the answering computer used.
fn receipt(host: &str, at: i64, cap: &str, value: u64) -> Value {
    json!({"file":"hosts.json","host":host,"at":at,
        "values":[{"key":["hosts",host,"caps",cap],"value":value}]})
}

#[test]
fn the_schema_accepts_the_real_output_and_a_silent_host_keeps_its_data() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    put(
        path,
        "state/runs/run-one/record.json",
        json!({"run_id":"run-one","status":"running","item_key":"proj:ITEM","started":1}),
    );
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    put(
        path,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":"/x"}}}),
    );
    put(
        path,
        ".local/state/plangraph/agents-view.json",
        json!({"hosts":[{"host":"far","readable":true,"collected_at":"2026-01-01T00:00:00Z",
            "agents":[{"name":"remote-worker","item":"proj:OTHER","state":"running"}],
            "disks":[{"name":"/","used_gb":1.0,"free_gb":2.0,"total_gb":3.0,"watched":true,
                "reason":null}]}]}),
    );
    // No ssh on the search path: the remote host cannot answer.
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["agents-view", "--json", "--write"])
        .env_clear()
        .env("HOME", path)
        .env("HOSTNAME", "here")
        .env("PATH", path)
        .env("PLANGRAPH_SPAWN_STATE", path.join("state"))
        .env("PLANGRAPH_OVERFLOW_HOSTS", path.join("overflow.json"))
        .env("PLANGRAPH_SCRUB_WORDS", path.join("words.txt"))
        .env("PLANGRAPH_AGENTS_PROC", path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    let schema: Value = serde_json::from_str(include_str!(
        "../../../src/plangraph/web/agents_schema.json"
    ))
    .unwrap();
    let stored: Value = serde_json::from_slice(
        &fs::read(path.join(".local/state/plangraph/agents-view.json")).unwrap(),
    )
    .unwrap();
    for view in [&data, &stored] {
        let hosts = view["hosts"].as_array().unwrap();
        assert_eq!(hosts.len(), 2);
        for host in hosts {
            // No computer here has a drive that limits it, so that field is not there.
            let mut fields = listed(&schema, &["host_fields"]);
            fields.retain(|field| *field != "limited_by_drive");
            assert_eq!(keys(host), fields);
            if let Some(reason) = host["reason"].as_str() {
                assert!(listed(&schema, &["reasons"]).contains(&reason), "{reason}");
            }
            for failed in host["failed_sources"].as_array().unwrap() {
                let source = failed["source"].as_str().unwrap();
                let reason = failed["reason"].as_str().unwrap();
                let reasons = listed(&schema["failed_sources"], &[source]);
                assert!(reasons.contains(&reason), "{source} {reason}");
            }
            for row in host["agents"].as_array().unwrap() {
                assert_eq!(keys(row), listed(&schema, &["fields", "data_fields"]));
            }
        }
        assert_eq!(hosts[0]["agents"][0]["project"], "proj");
        assert_eq!(hosts[0]["agents"][0]["state"], "unknown");
        assert_eq!(hosts[1]["reason"], "ssh_failed");
        assert_eq!(hosts[1]["collected_at"], "2026-01-01T00:00:00Z");
        assert_eq!(hosts[1]["agents"][0]["name"], "remote-worker");
        assert_eq!(hosts[1]["agents"][0]["stale"], true);
        // This computer lists its own disks, the silent one keeps those it had.
        let own = hosts[0]["disks"].as_array().unwrap();
        let kept = hosts[1]["disks"].as_array().expect("the kept disks");
        assert!(!own.is_empty() && kept.len() == 1, "{own:?} {kept:?}");
        for disk in own.iter().chain(kept) {
            assert_eq!(keys(disk), listed(&schema, &["disk_fields"]));
        }
        assert_eq!(kept[0]["used_gb"], 1.0);
    }
}

#[test]
fn a_written_inventory_is_named_in_one_line() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    put(
        path,
        "state/runs/run-one/record.json",
        json!({"run_id":"run-one","status":"running"}),
    );
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    put(
        path,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":"/x"}}}),
    );
    let run = |flags: &[&str]| {
        // No ssh on the search path: the remote host cannot answer.
        let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .arg("agents-view")
            .args(flags)
            .env_clear()
            .env("HOME", path)
            .env("HOSTNAME", "here")
            .env("PATH", path)
            .env("PLANGRAPH_SPAWN_STATE", path.join("state"))
            .env("PLANGRAPH_OVERFLOW_HOSTS", path.join("overflow.json"))
            .env("PLANGRAPH_SCRUB_WORDS", path.join("words.txt"))
            .env("PLANGRAPH_AGENTS_PROC", path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(
        run(&["--write"]),
        "agents-view: hosts read 1 of 2, rows 1, failed sources: here claude-jobs, here sessions\n"
    );
    let stored = path.join(".local/state/plangraph/agents-view.json");
    let stored: Value = serde_json::from_str(&fs::read_to_string(stored).unwrap()).unwrap();
    assert_eq!(
        stored["hosts"][0]["agents"][0]["name"], "run-one",
        "{stored}"
    );
    // The whole inventory is still printed where it is asked for.
    let printed: Value = serde_json::from_str(&run(&["--write", "--json"])).unwrap();
    assert_eq!(printed["hosts"][0]["host"], "here", "{printed}");
}

#[test]
fn registry_receipt_comes_from_resource_measurement_and_stays_private() {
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
    let first = run(&["--local", "--json", "--settings-receipts"]);
    assert_eq!(first["hosts"][0]["host"], "[redacted]");
    let limit = |data: &Value, suffix: &str| {
        data["settings_loads"]["near"]
            .as_array()
            .unwrap()
            .iter()
            .find(|load| load["values"][0]["key"].as_array().unwrap().last().unwrap() == suffix)
            .unwrap()
            .clone()
    };
    assert_eq!(limit(&first, "mem_floor_mb")["values"][0]["value"], 1024);
    assert_eq!(limit(&first, "max_runs")["values"][0]["value"], 99);
    let written = run(&["--local", "--json", "--write"]);
    assert_eq!(keys(&written), ["generated_at", "hosts"]);
    let stored = || serde_json::from_slice::<Value>(&fs::read(path.join(STORED)).unwrap()).unwrap();
    assert!(limit(&stored(), "implement")["at"].is_i64());
    let mut changed = registry(2048);
    changed["hosts"][0]["warmup"]["ramp_mb"] = json!({});
    put(path, "admission/plangraph/hosts.json", changed);
    run(&["--local", "--json", "--write"]);
    assert!(stored()["settings_loads"]["near"]
        .as_array()
        .unwrap()
        .iter()
        .all(|load| load["values"][0]["key"].as_array().unwrap().last().unwrap() != "implement"));
    let retained = stored()["settings_loads"].clone();
    assert_ne!(limit(&stored(), "mem_floor_mb")["at"], Value::Null);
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
    run(&["--local", "--write", "--json"]);
    assert_eq!(stored()["settings_loads"], retained);
    fs::remove_file(path.join("admission/plangraph/hosts.json")).unwrap();
    run(&["--local", "--write", "--json"]);
    assert_eq!(stored()["settings_loads"], retained);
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
    let collect = |at| {
        let reply = json!({"hosts":[{"readable":true,"agents":[]}],
            "settings_loads":{"former":[receipt("former", at, "max_runs", 11)]}});
        let script = format!("#!/bin/sh\n[ $# -gt 0 ] || exit 0\nprintf '%s' '{reply}'\n");
        pg_worker_core::executable_test_support::write_ready_script(path, "ssh", &script);
        let result = receipt_command(path).arg("--write").output().unwrap();
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<Value>(&fs::read(path.join(STORED)).unwrap()).unwrap()
    };
    let future = collect(now + 3000);
    let loads = |data: &Value| data["settings_loads"]["far"].clone();
    assert!(future["settings_loads"].get("former").is_none());
    assert_eq!(loads(&future)[0]["at"], now - 20);
    assert_eq!(loads(&future)[0]["stale"], true);
    assert_eq!(loads(&future)[1]["at"], now - 30);
    let current = collect(now - 5);
    assert_eq!(current["hosts"][1]["readable"], true);
    assert_eq!(loads(&current)[0], receipt("far", now - 5, "max_runs", 11));
    let mut retained = receipt("far", now - 30, "max_writers", 5);
    retained["stale"] = true.into();
    assert_eq!(loads(&current)[1], retained);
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
    let at = chrono::Utc::now().timestamp();
    let answer = json!({"hosts":[],"settings_loads":{"far":[receipt("far", at, "max_runs", 11)]}});
    pg_worker_core::run::record_io::atomic_write_private(&stored, answer.to_string().as_bytes())
        .unwrap();
    drop(lock);
    assert!(waiting.wait().unwrap().success());
    let inventory: Value = serde_json::from_slice(&fs::read(stored).unwrap()).unwrap();
    assert_eq!(inventory["settings_loads"]["far"][0]["at"], at);
    assert_ne!(inventory["settings_loads"]["far"][0]["stale"], true);
    assert_eq!(
        inventory["settings_loads"]["far"][0]["values"][0]["value"],
        11
    );
}
