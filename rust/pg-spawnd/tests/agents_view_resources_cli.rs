//! How full each computer is, read from the real command and held against admission.
#![cfg(target_os = "linux")]
mod agents_view_support;
use agents_view_support::*;
use serde_json::{json, Value};
use std::{fs, io::Write, path::Path, process::Stdio};

const OLD: &str = "2026-01-01T00:00:00Z";

/// One answer of the writer policy command.
fn admission(home: &Path, action: &str, request: Value) -> Value {
    let mut child = command(home, "")
        .args(["native-writer-policy", action])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{action}: {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// The size of this computer's memory in MiB.
fn mem_total_mb() -> u64 {
    let text = fs::read_to_string("/proc/meminfo").unwrap();
    let line = text.lines().find(|l| l.starts_with("MemTotal:")).unwrap();
    line.split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u64>()
        .unwrap()
        / 1024
}

#[test]
fn a_host_reports_the_limits_that_admission_applies() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let registry = computer(
        path,
        "box-a",
        "writer_places = 1\ncpu_load_threshold = 0.5\n",
    );
    let data = view(path, "", &["--json", "--write", "--local"]);
    let resources = &data["hosts"][0]["resources"];

    // The places are the verbs' limit, counted as native writer admission counts.
    let profile = admission(
        path,
        "host-profile",
        json!({"registry":registry,"name":"box-a"}),
    );
    let machine = std::thread::available_parallelism().unwrap().get();
    let places = admission(
        path,
        "places",
        json!({"profile":profile,"cores":machine,"total_mb":mem_total_mb()}),
    );
    let capacity = admission(
        path,
        "capacity",
        json!({"profile":profile,"card":{},"places":places,"state":path.join("state")}),
    );
    assert_eq!(capacity, json!([1, 1]));
    assert_eq!(
        resources["places"],
        json!({"used":capacity[0],"allowed":capacity[1]})
    );

    // Each limit is below the size of the machine by the reserve that its gate keeps.
    let cores = resources["cores"]["total"].as_u64().unwrap();
    assert!(cores > 0);
    assert_eq!(resources["cores"]["allowed"], tenth(cores as f64 * 0.5));
    assert!(resources["cores"]["used"].as_f64().is_some());

    let total_mb = mem_total_mb();
    let memory = &resources["memory_gb"];
    assert_eq!(memory["total"], tenth(total_mb as f64 / 1024.0));
    assert_eq!(
        memory["allowed"],
        tenth(total_mb.saturating_sub(1024) as f64 / 1024.0)
    );
    assert!(memory["used"].as_f64().unwrap() > 0.0);

    let disk = pg_worker_core::disk_runtime::disk_space(path).unwrap();
    assert_eq!(
        resources["disk_gb"]["total"],
        tenth(disk.total as f64 / GIB)
    );
    assert_eq!(
        resources["disk_gb"]["allowed"],
        tenth(disk.total.saturating_sub(5 << 30) as f64 / GIB)
    );
    assert!(resources["disk_gb"]["used"].as_f64().is_some());

    let history = path
        .join(".local/state/plangraph")
        .join(pg_worker_core::resource_history::FILE);
    let before = pg_worker_core::resource_history::read(&history).unwrap();
    assert_eq!(before.len(), 1);
    let measurement = &before[0].hosts[data["hosts"][0]["host"].as_str().unwrap()];
    assert_eq!(measurement.cpu, resources["cores"]["used"].as_f64());
    assert_eq!(measurement.memory, memory["used"].as_f64());

    let published = view(path, "", &["--publish"]);
    assert_eq!(
        pg_worker_core::resource_history::read(&history)
            .unwrap()
            .len(),
        1
    );
    let host = &published["hosts"][0];
    assert_eq!(host["host_id"], "here");
    assert!(seconds(&host["last_contact_at"]) >= seconds(&data["generated_at"]));
    assert_eq!(host["last_contact_at"].as_str().unwrap().len(), 20);
    assert_eq!(host["resources"]["places"], resources["places"]);
    assert_eq!(host["resources"]["memory_gb"]["allowed"], memory["allowed"]);
}

#[test]
fn an_unknown_number_is_null_and_never_zero() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    // No registry: no dispatcher cutoff and no memory floor is configured here.
    put(path, "words.txt", "# none\n");
    put(path, "state/runs", "not a directory");
    put(path, "state/sessions/one.json", json!({}));
    let resources = view(path, "", &["--json", "--local"])["hosts"][0]["resources"].clone();
    assert_eq!(resources["cores"]["allowed"], Value::Null);
    assert_eq!(resources["memory_gb"]["allowed"], Value::Null);
    assert_eq!(resources["places"]["used"], Value::Null);
    assert!(resources["memory_gb"]["total"].as_f64().unwrap() > 0.0);

    // A registry row without the plangraph checkout does not say which profile applies.
    put(
        path,
        ".config/plangraph/hosts.json",
        json!({"version":1,"self":"box-c","hosts":[{"id":"box-c","aliases":[]}]}),
    );
    let resources = view(path, "", &["--json", "--local"])["hosts"][0]["resources"].clone();
    assert_eq!(resources["places"]["allowed"], Value::Null);
    assert_eq!(resources["memory_gb"]["allowed"], Value::Null);
}

#[test]
fn a_silent_host_keeps_its_last_numbers_and_their_time() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    computer(path, "box-a", "");
    put(
        path,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":"/x"},
            "older":{"ssh":"older.invalid","spawner_src":"/x"}}}),
    );
    let resources = json!({"cores":{"used":1.5,"allowed":6.4,"total":8},
        "memory_gb":{"used":10.2,"allowed":25.0,"total":31.0},
        "disk_gb":{"used":100.0,"allowed":495.0,"total":500.0},
        "places":{"used":2,"allowed":null}});
    put(
        path,
        ".local/state/plangraph/agents-view.json",
        json!({"hosts":[
            {"host":"far","readable":true,"collected_at":OLD,"last_contact_at":OLD,
                "agents":[],"resources":resources,"failed_sources":[
                    {"source":"places","reason":"timeout"},
                    {"source":"runs","reason":"denied"}]},
            // Written before the file carried resources.
            {"host":"older","readable":true,"collected_at":OLD,
                "agents":[{"name":"remote-worker","state":"running"}]}]}),
    );
    // No ssh on the search path: neither host can answer.
    let data = view(path, "", &["--json", "--write"]);
    let published = view(path, "", &["--publish"]);
    for hosts in [&data["hosts"], &published["hosts"]] {
        let far = &hosts[1];
        assert_eq!(far["host_id"], "far", "{far}");
        assert_eq!(far["readable"], false, "{far}");
        assert_eq!(far["stale"], true, "{far}");
        assert_eq!(far["last_contact_at"], OLD, "{far}");
        assert_eq!(far["resources"], resources, "{far}");
        // The reason of a number goes with the number, the reason of the rows does not.
        let cut = json!([{"source":"places","reason":"timeout"}]);
        assert_eq!(far["failed_sources"], cut, "{far}");
        let older = &hosts[2];
        assert_eq!(older["last_contact_at"], OLD, "{older}");
        assert_eq!(older["agents"][0]["name"], "remote-worker", "{older}");
        assert_eq!(older["resources"]["places"]["used"], Value::Null, "{older}");
    }
}

#[test]
fn publication_keeps_only_the_numbers_of_the_resources() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    put(path, "words.txt", "# none\n");
    put(
        path,
        ".local/state/plangraph/agents-view.json",
        json!({"hosts":[{"host":"far","readable":true,"agents":[],
            "last_contact_at":"2026-01-01T00:00:00.5Z",
            "resources":{"cores":{"used":"/secret/path","allowed":-1,"total":8,"note":"x"},
                "places":7,"secret":"y"}}]}),
    );
    let host = view(path, "", &["--publish"])["hosts"][0].clone();
    let unknown = json!({"used":null,"allowed":null,"total":null});
    assert_eq!(host["last_contact_at"], Value::Null);
    assert_eq!(
        host["resources"],
        json!({"cores":{"used":null,"allowed":null,"total":8},"memory_gb":unknown,
            "disk_gb":unknown,"places":{"used":null,"allowed":null}})
    );
}

#[test]
fn the_numbers_of_another_host_come_from_that_host() {
    let near = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir().unwrap();
    let path = near.path();
    computer(path, "box-a", "writer_places = 1\n");
    computer(far.path(), "far", "writer_places = 3\n");
    let search = ssh_to(path, far.path(), "");
    let data = view(path, &search, &["--json"]);
    let hosts = &data["hosts"];
    assert_eq!(hosts[0]["resources"]["places"]["allowed"], 1, "{data}");
    assert_eq!(
        hosts[1]["resources"]["places"],
        json!({"used":1,"allowed":3}),
        "{data}"
    );
    assert!(
        seconds(&hosts[1]["last_contact_at"]) >= seconds(&data["generated_at"]),
        "{data}"
    );

    // A host that answers but cannot read its agent sources has still answered.
    fs::remove_dir_all(far.path().join("state/runs")).unwrap();
    let table = far.path().join("5");
    fs::create_dir(&table).unwrap();
    let pipe = std::process::Command::new("mkfifo")
        .arg(table.join("stat"))
        .status();
    assert!(pipe.unwrap().success());
    let data = view(path, &search, &["--json"]);
    let answered = &data["hosts"][1];
    assert_eq!(answered["readable"], false, "{data}");
    assert_eq!(
        answered["resources"]["places"],
        json!({"used":0,"allowed":3}),
        "{data}"
    );
    assert!(
        seconds(&answered["last_contact_at"]) >= seconds(&data["generated_at"]),
        "{data}"
    );
}
