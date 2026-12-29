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
        json!({"self":"near","hosts":[{
            "id":"near","caps":{"mem_floor_mb":floor,"max_runs":99}
        }]})
    };
    put(path, "admission/plangraph/hosts.json", registry(1024));
    put(path, "routing/hosts.json", registry(2048));
    fs::create_dir(path.join("state")).unwrap();
    fs::write(path.join("words"), "re:^near$\n").unwrap();
    let run = |flags: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .arg("agents-view")
            .args(flags)
            .env_clear()
            .env("HOME", path)
            .env("HOSTNAME", "near")
            .env("PATH", path)
            .env("PLANGRAPH_AGENTS_PROC", path)
            .env("XDG_CONFIG_HOME", path.join("admission"))
            .env(
                "PLANGRAPH_OVERFLOW_HOSTS",
                path.join("routing/overflow.json"),
            )
            .env("PLANGRAPH_SPAWN_STATE", path.join("state"))
            .env("PLANGRAPH_SCRUB_WORDS", path.join("words"))
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let first = run(&["--local", "--json", "--write"]);
    assert_eq!(first["hosts"][0]["host"], "[redacted]");
    let memory = |data: &Value| {
        data["settings_loads"]["near"]
            .as_array()
            .unwrap()
            .iter()
            .find(|load| {
                load["values"][0]["key"] == json!(["hosts", "near", "caps", "mem_floor_mb"])
            })
            .unwrap()
            .clone()
    };
    assert_eq!(memory(&first)["values"][0]["value"], 1024);
    assert!(first["settings_loads"]["near"]
        .as_array()
        .unwrap()
        .iter()
        .any(|load| {
            load["values"][0]["key"] == json!(["hosts", "near", "caps", "max_runs"])
                && load["values"][0]["value"] == 99
        }));
    let previous = memory(&first)["at"].clone();
    put(
        path,
        "admission/plangraph/hosts.json",
        json!({"self":"near","hosts":[{
            "id":"near","caps":{"max_runs":12}
        }]}),
    );
    let changed = run(&["--local", "--json", "--write"]);
    assert_eq!(memory(&changed)["at"], previous);
    assert_eq!(memory(&changed)["stale"], true);
    fs::remove_file(path.join("admission/plangraph/hosts.json")).unwrap();
    let later = run(&["--local", "--json", "--write"]);
    assert_eq!(later["hosts"][0]["readable"], true);
    assert_eq!(memory(&later)["at"], previous);
    assert_eq!(memory(&later)["stale"], true);
    let published = run(&["--publish"]);
    assert!(!published.to_string().contains("settings_loads"));
    assert!(!published.to_string().contains("near"));
}

#[test]
fn public_agent_schema_refuses_a_settings_receipt_field() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../src/plangraph/web/agents_schema.json"
    ))
    .unwrap();
    let fields = listed(&schema, &["host_fields"]);
    let accepts = |host: &Value| keys(host).iter().all(|key| fields.contains(key));
    let mut row = json!({"host":"near","agents":[]});
    assert!(accepts(&row));
    row["settings_loads"] = json!([]);
    assert!(!accepts(&row));
}
