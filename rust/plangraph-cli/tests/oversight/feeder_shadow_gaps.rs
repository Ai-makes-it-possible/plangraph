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

/// A queued claim is no placement yet, and an aged-out start row keeps its permission.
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
            "status":status,"item_key":item,"push_ref":"refs/heads/lane/feeder-fixture",
            "writer_status_path":format!("/fixture/status-{id}/status.txt")});
        fs::write(dir.join("record.json"), row.to_string()).unwrap();
    };
    write_run("run-queued", "queue_claimed", "demo:A");
    write_run("run-resumed", "running", "demo:B");
    fs::create_dir_all(&feeder).unwrap();
    let shadow = json!([{"at":now-1,"host":"code","batches":[["demo:A"],["demo:B"]],
        "idle_slots":0,"reason":"eligible","refusals":[],"outcome":"proposed",
        "reason_code":"eligible"}]);
    fs::write(feeder.join("shadow.json"), shadow.to_string()).unwrap();
    fs::write(
        feeder.join("permitted-starts.txt"),
        "/fixture/status-run-queued/status.txt\n/fixture/status-run-resumed/status.txt\n",
    )
    .unwrap();
    let open = pass_with_old_timer(home.path());
    assert!(!open.contains("without a permitted start"), "{open}");
    assert!(!open.contains("differs from actual placements"), "{open}");
}
