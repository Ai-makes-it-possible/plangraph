//! What measuring a computer may cost and change, and when its numbers are dated and marked.
#![cfg(target_os = "linux")]
mod agents_view_support;
use agents_view_support::*;
use serde_json::{json, Value};
use std::{fs, os::unix::ffi::OsStrExt, process::Command};

/// Put a pipe without a writer at `path`: opening it blocks like a hung file system.
fn hang(path: &std::path::Path) {
    fs::remove_file(path).unwrap();
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: the name is a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
}

#[test]
fn a_hung_file_system_costs_no_agent_rows() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    computer(path, "box-a", "");
    hang(&path.join("checkout/configuration/hosts/box-a.toml"));

    let data = view(path, "", &["--json", "--local"]);
    let host = &data["hosts"][0];
    assert_eq!(host["readable"], true, "{data}");
    assert_eq!(host["agents"].as_array().unwrap().len(), 1, "{data}");
    let unknown = json!({"used":null,"allowed":null,"total":null});
    let resources = &host["resources"];
    assert_eq!(resources["cores"], unknown, "{data}");
    assert_eq!(resources["disk_gb"], unknown, "{data}");
    assert_eq!(resources["places"], json!({"used":null,"allowed":null}));
    // What did not hang is measured.
    assert!(resources["memory_gb"]["total"].as_f64().unwrap() > 0.0);
    // The answer arrived when the time limit of the measurement ended.
    let waited = seconds(&host["last_contact_at"]) - seconds(&data["generated_at"]);
    assert!((2..=20).contains(&waited), "{data}");
}

#[test]
fn an_answer_is_dated_when_it_arrives() {
    let near = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir().unwrap();
    computer(near.path(), "box-a", "");
    computer(far.path(), "far", "");
    let search = ssh_to(near.path(), far.path(), 2);
    let data = view(near.path(), &search, &["--json", "--write"]);
    let host = &data["hosts"][1];
    assert_eq!(host["readable"], true, "{data}");
    let waited = seconds(&host["last_contact_at"]) - seconds(&data["generated_at"]);
    assert!(waited >= 2, "{data}");
    let published = view(near.path(), &search, &["--publish"]);
    assert_eq!(
        published["hosts"][1]["last_contact_at"],
        host["last_contact_at"]
    );
}

#[test]
fn places_are_unknown_without_a_registry_row_and_trusted_checkout() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let places =
        || view(path, "", &["--json", "--local"])["hosts"][0]["resources"]["places"].clone();
    let unknown = json!({"used":null,"allowed":null});
    put(path, "words.txt", "# none\n");
    // No state folder: nothing says how many writers run here.
    assert_eq!(places(), unknown);
    // A state folder without a runs folder: admission counts a missing runs folder as zero
    // there, and so does the inventory. The limit stays unknown without a registry.
    put(path, "state/sessions/one.json", json!({}));
    assert_eq!(places(), json!({"used":0,"allowed":null}));
    // A registry that does not name this computer, and a row without a checkout.
    for registry in [
        json!({"version":1,"self":"box-c","hosts":[{"id":"box-d","aliases":[]}]}),
        json!({"version":1,"self":"box-c","hosts":[{"id":"box-c","aliases":[]}]}),
    ] {
        put(path, ".config/plangraph/hosts.json", &registry);
        assert_eq!(places()["allowed"], Value::Null, "{registry}");
    }
}

#[test]
fn counting_the_places_finishes_no_run() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    computer(path, "box-a", "writer_places = 3\n");
    let mut gone = Command::new("true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    let record = "state/runs/run-orphan/record.json";
    put(
        path,
        record,
        json!({"run_id":"run-orphan","run_kind":"native-codex","role":"implement",
            "status":"running","started":1.0,"supervisor_pid":pid}),
    );
    let before = fs::read(path.join(record)).unwrap();
    let data = view(path, "", &["--json", "--local"]);
    // The abandoned run holds no place, as for admission, and stays as it was.
    assert_eq!(
        data["hosts"][0]["resources"]["places"],
        json!({"used":1,"allowed":3}),
        "{data}"
    );
    assert_eq!(fs::read(path.join(record)).unwrap(), before);
}

#[test]
fn the_stale_mark_follows_the_rows_and_leaves_the_numbers() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    put(path, "words.txt", "# none\n");
    let old = "2026-01-01T00:00:00Z";
    let resources = json!({"cores":{"used":1.5,"allowed":6.4,"total":8},
        "memory_gb":{"used":10.2,"allowed":25.0,"total":31.0},
        "disk_gb":{"used":100.0,"allowed":495.0,"total":500.0},
        "places":{"used":2,"allowed":4}});
    put(
        path,
        ".local/state/plangraph/agents-view.json",
        json!({"hosts":[
            // It answered once and has never given rows.
            {"host":"far","readable":false,"reason":"source_unreadable","agents":[],
                "last_contact_at":old,"resources":resources}]}),
    );
    let host = view(path, "", &["--publish"])["hosts"][0].clone();
    assert_eq!(host["stale"], false, "{host}");
    assert_eq!(host["last_contact_at"], old, "{host}");
    assert_eq!(host["resources"], resources, "{host}");
    let schema: Value = serde_json::from_str(include_str!(
        "../../../src/plangraph/web/agents_schema.json"
    ))
    .unwrap();
    let described = schema["description"].as_str().unwrap_or_default();
    assert!(described.contains("last_contact_at"), "{described}");
}
