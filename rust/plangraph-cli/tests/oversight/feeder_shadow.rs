use super::{fs, oversight, oversight_command};
use serde_json::{json, Value};
use std::path::Path;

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
        inbox.contains("live feeder placement during the dry-only hold"),
        "{inbox}"
    );
}

const EXAMPLE_REGISTRY: &str = include_str!("../../../../docs/schemas/examples/hosts.example.json");

/// A home holding the given registry and site file.
fn home_with(registry: &str, site: Option<&str>) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    fs::create_dir_all(home.path().join(".local/state/plangraph/feeder")).unwrap();
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("hosts.json"), registry).unwrap();
    if let Some(site) = site {
        fs::write(config.join("site.toml"), site).unwrap();
    }
    home
}

/// Run the check with one live feeder writer on record; true when it raises the live alarm.
fn alarms(home: &Path, writer_host: Value) -> bool {
    let run_dir = home.join(".local/state/plangraph/runs/run-fixture");
    fs::create_dir_all(&run_dir).unwrap();
    let record = json!({"run_id":"run-fixture","role":"implement","host":writer_host,
        "started":chrono::Utc::now().timestamp(),"status":"running","item_key":"demo:A",
        "push_ref":"refs/heads/lane/feeder-a","writer_status_path":"/fixture/status-a/status.txt"});
    fs::write(run_dir.join("record.json"), record.to_string()).unwrap();
    let output = oversight_command(home)
        .env("PLANGRAPH_HOST_NAME", "code")
        .args(["run", "--check", "feeder.shadow"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    oversight(home, &["inbox", "--json"]).contains("live feeder placement during the dry-only hold")
}

fn grant(host: &str) -> String {
    format!("[feeder]\nlive_host = \"{host}\"\nlive_decision = \"D-1234\"\n")
}

/// A live writer is expected only on the one host the owner's site setting names.
#[test]
fn a_live_writer_is_accepted_only_on_the_named_host_with_the_setting() {
    let alarmed = |site: Option<String>, writer_host: Value| {
        alarms(
            home_with(EXAMPLE_REGISTRY, site.as_deref()).path(),
            writer_host,
        )
    };
    assert!(!alarmed(Some(grant("code")), json!("code")));
    assert!(!alarmed(Some(grant("devbox")), json!("devbox")));
    assert!(alarmed(None, json!("code")));
    assert!(alarmed(Some(grant("compact")), json!("code")));
    assert!(alarmed(Some(grant("code")), json!("compact")));
    assert!(alarmed(
        Some("[feeder]\nlive_host = \"code\"".into()),
        json!("code")
    ));
    assert!(alarmed(Some(grant("code")), Value::Null));
    assert!(alarmed(Some(grant("code")), json!(7)));
}

/// A registered `code.` is another host than `code`; only an unlisted dot is the root dot.
#[test]
fn a_dotted_registry_host_is_not_the_granted_one() {
    let mut registry: Value = serde_json::from_str(EXAMPLE_REGISTRY).unwrap();
    registry["hosts"].as_array_mut().unwrap().push(json!({
        "id":"code.","class":"server","aliases":[],"transport":"local","os":"linux",
        "state_dir":"","caps":{"max_runs":0,"max_writers":0,"max_seats":0,"max_sessions":0,
        "mem_floor_mb":0},"warmup":{"warmup_s":0,"ramp_mb":{}},"session_mb":0,"roles":[],
        "repos":{}
    }));
    let alarmed = |registry: &str, writer_host: &str| {
        alarms(
            home_with(registry, Some(&grant("code"))).path(),
            json!(writer_host),
        )
    };
    assert!(alarmed(&registry.to_string(), "code."));
    assert!(!alarmed(&registry.to_string(), "code"));
    assert!(!alarmed(EXAMPLE_REGISTRY, "code."));
}

#[cfg(unix)]
fn mkfifo(path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `name` is a NUL-terminated path that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
}

/// Without a grant the check returns before it opens any registry.
#[cfg(unix)]
#[test]
fn the_check_opens_no_registry_without_a_grant() {
    use std::os::unix::fs::OpenOptionsExt;
    let home = home_with(EXAMPLE_REGISTRY, Some("[paths]\nhosts = \"~/pipe.json\"\n"));
    let pipe = home.path().join("pipe.json");
    mkfifo(&pipe);
    let writer = {
        let pipe = pipe.clone();
        std::thread::spawn(move || {
            drop(fs::OpenOptions::new().write(true).open(pipe).unwrap());
        })
    };
    assert!(alarms(home.path(), json!("code")));
    assert!(!writer.is_finished(), "the registry was opened");
    let reader = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&pipe)
        .unwrap();
    writer.join().unwrap();
    drop(reader);
}

/// With a grant, a registry that is a pipe without a writer does not stall the check.
#[cfg(unix)]
#[test]
fn a_pipe_for_a_registry_does_not_stall_the_check() {
    let site = format!("{}[paths]\nhosts = \"~/pipe.json\"\n", grant("code"));
    let home = home_with(EXAMPLE_REGISTRY, Some(&site));
    mkfifo(&home.path().join("pipe.json"));
    assert!(alarms(home.path(), json!("code")));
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
