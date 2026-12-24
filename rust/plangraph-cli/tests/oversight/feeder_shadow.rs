use super::{fs, oversight, oversight_command};
use serde_json::{json, Value};

/// Compare a healthy and failed tick to real runs, including a missing fleet member.
#[test]
fn feeder_shadow_exports_failed_ticks_and_missing_host_coverage() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state/plangraph");
    let feeder = state.join("feeder");
    let writer = state.join("runs/run-fixture");
    let config = home.path().join(".config/plangraph");
    for dir in [&feeder, &writer, &config] {
        fs::create_dir_all(dir).unwrap();
    }
    let mut registry: Value = serde_json::from_str(include_str!(
        "../../../../docs/schemas/examples/hosts.example.json"
    ))
    .unwrap();
    registry["hosts"]
        .as_array_mut()
        .unwrap()
        .retain(|row| row["id"] == "code" || row["id"] == "compact");
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    let now = chrono::Utc::now().timestamp();
    fs::write(
        feeder.join("shadow.json"),
        json!([
            {"at":now-3,"host":"fixture-local","batches":[["demo:A"]],"idle_slots":1,
                "reason":"ram","refusals":["ram"],"outcome":"proposed","reason_code":"eligible"},
            {"at":now-1,"host":"fixture-local","batches":[],"idle_slots":0,
                "reason":"invalid policy","refusals":["invalid policy"],"outcome":"unavailable",
                "reason_code":"policy_invalid"}
        ])
        .to_string(),
    )
    .unwrap();
    fs::write(
        writer.join("record.json"),
        json!({
            "run_id":"run-fixture","started":now-2,"role":"implement","host":"fixture-other",
        "status":"running","item_key":"demo:A","push_ref":"refs/heads/lane/feeder-a",
        "writer_status_path":"/fixture/status-a/status.txt"
        })
        .to_string(),
    )
    .unwrap();
    let output = oversight_command(home.path())
        .env("PLANGRAPH_HOST_NAME", "fixture-local")
        .args(["run", "--check", "feeder.shadow"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let shadow: Value = serde_json::from_str(
        stdout
            .lines()
            .find_map(|line| line.strip_prefix("FEEDER-SHADOW "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(shadow["failed_ticks"][0]["reason_code"], "policy_invalid");
    assert_eq!(shadow["shadow_only"][0]["host"], "fixture-local");
    assert_eq!(shadow["placed_only"][0]["host"], "fixture-other");
    assert_eq!(shadow["idle"][0]["slots"], 1);
    assert_eq!(shadow["live_feeder_runs"][0]["run_id"], "run-fixture");
    let output = oversight_command(home.path())
        .env("PATH", home.path())
        .args(["inbox", "--role", "overseer", "--hosts", "all"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let inbox = String::from_utf8(output.stdout).unwrap();
    assert!(
        inbox.contains("FEEDER-SHADOW compact missing or stale comparison"),
        "{inbox}"
    );
    assert!(
        inbox.contains("live feeder writer without a permitted start on record"),
        "{inbox}"
    );
}

/// A healthy pass clears the old alert and an older active writer starts a new urgent episode.
#[test]
fn feeder_shadow_alarm_clears_and_notifies_again() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let state = home.join(".local/state/plangraph");
    let feeder = state.join("feeder");
    let run_dir = state.join("runs/run-fixture");
    fs::create_dir_all(&feeder).unwrap();
    fs::create_dir_all(&run_dir).unwrap();
    let config = home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    let mut registry: Value = serde_json::from_str(include_str!(
        "../../../../docs/schemas/examples/hosts.example.json"
    ))
    .unwrap();
    registry["hosts"]
        .as_array_mut()
        .unwrap()
        .retain(|row| row["id"] == "code");
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();

    let now = chrono::Utc::now().timestamp();
    let shadow = json!([{"at":now-1,"host":"code","batches":[],"idle_slots":1,
        "reason":"idle","refusals":[],"outcome":"refused","reason_code":"idle"}]);
    fs::write(feeder.join("shadow.json"), shadow.to_string()).unwrap();
    let run = || {
        let output = oversight_command(home)
            .env("PLANGRAPH_HOST_NAME", "code")
            .args(["run", "--check", "feeder.shadow"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        output
    };
    let inbox = |flags: &[&str]| -> Vec<Value> {
        let args = [&["inbox", "--json"][..], flags].concat();
        let out = oversight(home, &args);
        serde_json::from_str(out.lines().nth(1).unwrap()).unwrap()
    };
    let show = || oversight(home, &["inbox", "--role", "overseer", "--hosts", "all"]);
    assert!(show().contains("FEEDER-SHADOW code missing or stale comparison"));
    run();
    assert!(inbox(&["--open"]).is_empty());
    assert!(show().contains("FEEDER-SHADOW code {"));
    let exported = oversight(home, &["inbox", "--json", "--coverage"]);
    assert_eq!(exported.lines().nth(1), Some("[]"));
    assert!(exported
        .lines()
        .nth(2)
        .unwrap()
        .starts_with("FEEDER-SHADOW {"));

    let active = json!({"run_id":"run-fixture","role":"implement","host":"code",
        "started":now-3600,"status":"running","push_ref":"refs/heads/lane/feeder-fixture",
        "item_key":"demo:A","writer_status_path":"/fixture/status-a/status.txt"});
    let path = run_dir.join("record.json");
    let first = || inbox(&["--open"]).pop().unwrap();
    fs::write(&path, active.to_string()).unwrap();
    let output = run();
    let finding = first();
    assert_eq!(finding["severity"], "URGENT");
    let id = finding["id"].as_str().unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("NOTIFY-FAILED {id}")));
    oversight(home, &["ack", id, "--item", "demo:A"]);
    assert!(inbox(&["--open", "--actionable"]).is_empty());

    let mut ended = active.clone();
    ended["status"] = json!("completed");
    fs::write(&path, ended.to_string()).unwrap();
    fs::remove_file(feeder.join("shadow.json")).unwrap();
    run();
    fs::write(feeder.join("shadow.json"), shadow.to_string()).unwrap();
    for _ in 0..2 {
        run();
    }
    let live_key = finding["key"].as_str().unwrap();
    assert!(inbox(&["--open"]).iter().all(|row| row["key"] != live_key));
    run();
    assert!(inbox(&["--open"]).is_empty());
    assert_eq!(inbox(&[])[0]["state"], "cleared");
    assert!(show().contains("FEEDER-SHADOW code {"));

    let mut active = active;
    active.as_object_mut().unwrap().remove("started");
    fs::write(&path, active.to_string()).unwrap();
    let output = run();
    assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("NOTIFY-FAILED {id}")));
    let reopened = inbox(&["--open", "--actionable"]).pop().unwrap();
    assert_eq!(reopened["id"], id);
    assert_eq!(reopened["severity"], "URGENT");
    assert_eq!(reopened["reopened"], 1);
    assert!(reopened["ack"].is_null());
}

/// A running feeder unit that records nothing is its own finding, and a writer whose start is on
/// this computer's record does not raise the live alarm.
#[cfg(unix)]
#[test]
fn feeder_shadow_reports_a_silent_unit_and_knows_permitted_starts() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let state = home.join(".local/state/plangraph");
    let feeder = state.join("feeder");
    let run_dir = state.join("runs/run-fixture");
    let config = home.join(".config/plangraph");
    let bin = home.join("bin");
    for dir in [&feeder, &run_dir, &config, &bin] {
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
    let shown = home.join("timer");
    write_private_executable(
        bin.join("systemctl"),
        format!(
            "#!/bin/sh\n[ \"$1 $2 $3\" = '--user show pg-feeder.timer' ] || exit 1\n/bin/cat '{}'",
            shown.display()
        ),
    );
    // A bus client that confirms each line: an unconfirmed urgent line stays open until sent.
    let client = home.join(".local/bin");
    fs::create_dir_all(&client).unwrap();
    write_private_executable(
        client.join("fleet-msg"),
        "#!/bin/sh\necho 'sent 1f seq=1'\n",
    );
    let now = chrono::Utc::now().timestamp();
    let timer_since = |at: i64| {
        let at = chrono::DateTime::from_timestamp(at, 0).unwrap();
        let at = at.format("%a %Y-%m-%d %H:%M:%S UTC");
        fs::write(
            &shown,
            format!("ActiveState=active\nActiveEnterTimestamp={at}\n"),
        )
        .unwrap();
    };
    let record = |at| {
        let row = json!([{"at":at,"host":"code","batches":[],"idle_slots":1,
            "reason":"idle","refusals":[],"outcome":"refused","reason_code":"idle"}]);
        fs::write(feeder.join("shadow.json"), row.to_string()).unwrap();
    };
    let run = || {
        let output = oversight_command(home)
            .env("PATH", &bin)
            .env("PLANGRAPH_HOST_NAME", "code")
            .env("PG_HOST_ROLES", "worker")
            .args(["run", "--check", "feeder.shadow"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        output
    };
    let exported = |output: &std::process::Output| -> Value {
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find_map(|line| line.strip_prefix("FEEDER-SHADOW "));
        serde_json::from_str(line.unwrap()).unwrap()
    };
    let open = || oversight(home, &["inbox", "--json", "--open"]);
    let silent = "feeder unit runs but writes no shadow record";
    record(now - 601);
    timer_since(now);
    run();
    assert!(!open().contains(silent), "just started: {}", open());
    timer_since(now - 3600);
    run();
    assert!(open().contains(silent), "{}", open());
    fs::remove_file(&shown).unwrap();
    for _ in 0..3 {
        run();
    }
    assert!(open().contains(silent), "unread timer: {}", open());
    timer_since(now - 3600);
    record(now - 1);
    for _ in 0..3 {
        run();
    }
    assert!(!open().contains(silent), "{}", open());

    let status = "/fixture/status-a/status.txt";
    let active = json!({"run_id":"run-fixture","role":"implement","host":"code",
        "started":now-60,"status":"running","push_ref":"refs/heads/lane/feeder-fixture",
        "item_key":"demo:A","writer_status_path":status});
    fs::write(run_dir.join("record.json"), active.to_string()).unwrap();
    let start = json!({"at":now-60,"event":"start","status_path":status});
    fs::write(feeder.join("starts.jsonl"), format!("{start}\n")).unwrap();
    run();
    let alarm = "without a permitted start on record";
    assert!(!open().contains(alarm), "{}", open());
    fs::remove_file(feeder.join("starts.jsonl")).unwrap();
    fs::create_dir(feeder.join("starts.jsonl")).unwrap();
    run();
    assert!(!open().contains(alarm), "unread record: {}", open());
    fs::remove_dir(feeder.join("starts.jsonl")).unwrap();
    // A damaged row makes the record unreadable: no alarm, no list of unpermitted writers, and
    // the placements are still compared.
    fs::write(feeder.join("starts.jsonl"), format!("{start}\n{{\"at\"\n")).unwrap();
    let output = run();
    assert!(!open().contains(alarm), "damaged record: {}", open());
    assert_eq!(exported(&output)["live_feeder_runs"], Value::Null);
    assert!(
        open().contains("differs from actual placements"),
        "{}",
        open()
    );
    fs::remove_file(feeder.join("starts.jsonl")).unwrap();
    record(now - 601);
    fs::write(config.join("hosts.json"), "{").unwrap();
    let degraded = exported(&run());
    assert_eq!(degraded["comparison_complete"], false);
    assert_eq!(degraded["coverage_gap"], "invalid host registry");
    assert_eq!(degraded["live_feeder_runs"][0]["run_id"], "run-fixture");
    assert!(open().contains(silent), "{}", open());
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    run();
    assert!(open().contains(alarm), "{}", open());
    // With the timer unreadable and no record, what was still observed clears.
    fs::remove_file(run_dir.join("record.json")).unwrap();
    record(now - 601);
    fs::remove_file(&shown).ok();
    for _ in 0..3 {
        run();
    }
    assert!(!open().contains(alarm), "ended writer: {}", open());
}
