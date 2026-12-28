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
            let mut actual = keys(host);
            actual.retain(|field| *field != "harness_sessions");
            assert_eq!(actual, fields);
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

/// The installed publication command removes telemetry even from previously stored inventories.
#[test]
fn agents_view_publish_omits_private_session_summaries() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let secret = "fixture-token";
    let inventory = ".local/state/plangraph/agents-view.json";
    put(
        path,
        inventory,
        json!({"hosts":[{"host":"sample-node","readable":true,"agents":[],
            "harness_sessions":{"complete":true,"records":[
                {"id":"0123456701234567","branch":secret,"started":1,"last":2}
            ]},"extra":secret}]}),
    );
    fs::write(path.join("words.txt"), "# none\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .env_clear()
        .env("HOME", path)
        .env("PLANGRAPH_SCRUB_WORDS", path.join("words.txt"))
        .args(["agents-view", "--publish"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let published = String::from_utf8(output.stdout).unwrap();
    assert!(published.contains("sample-node"));
    assert!(!published.contains(secret));
    assert!(!published.contains("harness_sessions"));
    assert!(fs::read_to_string(path.join(inventory))
        .unwrap()
        .contains(secret));
}
