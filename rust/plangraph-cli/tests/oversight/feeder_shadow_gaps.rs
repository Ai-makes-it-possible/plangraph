//! What a shadow pass must not conclude from a record it cannot read or a claim still queued.
#![cfg(unix)]

use super::{fs, oversight, oversight_command};
use serde_json::{json, Value};

/// One feeder.shadow pass on a host whose timer has run for an hour; returns the open inbox.
fn pass_with_old_timer(home: &std::path::Path) -> String {
    use pg_worker_core::executable_test_support::write_private_executable;

    let config = home.join(".config/plangraph");
    let bin = home.join("bin");
    for dir in [&config, &bin] {
        fs::create_dir_all(dir).unwrap();
    }
    let mut registry: Value = serde_json::from_str(include_str!(
        "../../../../docs/schemas/examples/hosts.example.json"
    ))
    .unwrap();
    registry["hosts"]
        .as_array_mut()
        .unwrap()
        .retain(|row| row["id"] == "code");
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    let since = chrono::Utc::now() - chrono::Duration::hours(1);
    let since = since.format("%a %Y-%m-%d %H:%M:%S UTC");
    write_private_executable(
        bin.join("systemctl"),
        format!("#!/bin/sh\nprintf 'ActiveState=active\\nActiveEnterTimestamp={since}\\n'\n"),
    );
    let output = oversight_command(home)
        .env("PATH", &bin)
        .env("PLANGRAPH_HOST_NAME", "code")
        .env("PG_HOST_ROLES", "worker")
        .args(["run", "--check", "feeder.shadow"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    oversight(home, &["inbox", "--json", "--open"])
}

/// A record that cannot be read does not show that the unit writes none.
#[test]
fn an_unreadable_shadow_record_is_not_a_silent_unit() {
    for unreadable in ["directory", "text"] {
        let home = tempfile::tempdir().unwrap();
        let path = home
            .path()
            .join(".local/state/plangraph/feeder/shadow.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if unreadable == "directory" {
            fs::create_dir(&path).unwrap();
        } else {
            fs::write(&path, "{torn").unwrap();
        }
        let open = pass_with_old_timer(home.path());
        assert!(
            !open.contains("writes no shadow record"),
            "{unreadable}: {open}"
        );
        assert!(open.contains("incomplete coverage"), "{unreadable}: {open}");
    }
}

/// A claimed queue entry is no placement yet and no missed proposal, and an aged-out start row
/// keeps its permission. The third batch, which nothing placed, makes the comparison visible.
#[test]
fn a_claimed_queue_entry_waits_and_a_kept_permission_counts() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state/plangraph");
    let feeder = state.join("feeder");
    let now = chrono::Utc::now().timestamp();
    let write_run = |id: &str, status: &str, item: &str| {
        let dir = state.join("runs").join(id);
        fs::create_dir_all(&dir).unwrap();
        let row = json!({"run_id":id,"role":"implement","host":"code","started":now-60,
            "status":status,"item_key":item,
            "push_ref":format!("refs/heads/lane/{}", pg_worker_core::feeder::lane::run_name(item)),
            "writer_status_path":format!("/fixture/status-{id}/status.txt")});
        fs::write(dir.join("record.json"), row.to_string()).unwrap();
    };
    write_run("run-queued", "queue_claimed", "demo:A");
    write_run("run-resumed", "running", "demo:B");
    fs::create_dir_all(&feeder).unwrap();
    let shadow = json!([{"at":now-1,"host":"code","batches":[["demo:A"],["demo:B"],["demo:C"]],
        "idle_slots":0,"reason":"eligible","refusals":[],"outcome":"proposed",
        "reason_code":"eligible"}]);
    fs::write(feeder.join("shadow.json"), shadow.to_string()).unwrap();
    // The queued writer has no permission on record: it counts as none only while it waits.
    fs::write(
        feeder.join("permitted-starts.txt"),
        "/fixture/status-run-resumed/status.txt\n",
    )
    .unwrap();
    let open = pass_with_old_timer(home.path());
    assert!(!open.contains("without a permitted start"), "{open}");
    let inbox: Value = serde_json::from_str(open.lines().last().unwrap()).unwrap();
    let seen = evidence(&inbox).unwrap_or_else(|| panic!("no comparison: {open}"));
    assert_eq!(seen["not_compared"], 1, "{seen}");
    assert_eq!(seen["matched"], 1, "{seen}");
    assert_eq!(
        seen["shadow_only"],
        json!([{"host":"code","items":["demo:C"]}]),
        "{seen}"
    );
}

/// The evidence object of the finding that compared the placements, wherever the inbox holds it.
fn evidence(value: &Value) -> Option<Value> {
    match value {
        Value::Object(map) if map.contains_key("shadow_only") => Some(value.clone()),
        Value::Object(map) => map.values().find_map(evidence),
        Value::Array(rows) => rows.iter().find_map(evidence),
        Value::String(text) if text.contains("shadow_only") => serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|inner| evidence(&inner)),
        _ => None,
    }
}
