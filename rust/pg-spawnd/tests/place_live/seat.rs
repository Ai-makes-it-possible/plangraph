use super::*;
use std::{io::Write, process::Stdio};

/// Change the probe without changing the last readiness report.
fn update_probe(fleet: &Fleet, host: &str, change: impl FnOnce(&mut Value)) {
    let path = fleet.root.path().join(format!("{host}.json"));
    let mut probe = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    change(&mut probe);
    fs::write(path, probe.to_string()).unwrap();
}

/// Run the seat adapter's live command with its actual JSON request.
fn choose(fleet: &Fleet, request: &Value) -> Value {
    choose_with_command(fleet, fleet.command(&[]), request)
}

fn choose_with_command(fleet: &Fleet, mut command: Command, request: &Value) -> Value {
    let mut child = command
        .args(["place", "--live", "--seat"])
        .arg(fleet.root.path())
        .arg(fleet.root.path().join("config/plangraph/hosts.json"))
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
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn seat_target_recheck_is_marked_in_the_journal() {
    let fleet = Fleet::new(&[]);
    fleet.host("origin", 0.0, 0, 0, Some(80 << 30));
    pg_worker_core::executable_test_support::write_executable(
        fleet.root.path().join("pg-spawnd"),
        "#!/bin/sh\nexec cat \"$FIXTURE_FLEET/origin.json\"\n",
    );
    let request = json!([
        "review",
        "origin",
        null,
        [null, 30000, {}, false, {}, {}, null],
        null,
        false,
        {},
        false,
        [1024, 1024]
    ]);
    assert_eq!(choose(&fleet, &request)[1]["host"], "origin");
    let mut command = fleet.command(&[]);
    command.env("PLANGRAPH_PLACED_HOST", "origin");
    assert_eq!(
        choose_with_command(&fleet, command, &request)[1]["host"],
        "origin"
    );
    let decisions = decisions(fleet.root.path());
    assert_eq!(decisions.len(), 2);
    assert_ne!(decisions[0]["target_recheck"], true);
    assert_eq!(decisions[1]["target_recheck"], true);
}

#[test]
fn seat_chooser_probes_the_named_checkout_on_the_remote_host() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let fleet = Fleet::new(&["worker"]);
    fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
    let root = fleet.root.path();
    let checkout = root.join("origin checkout");
    let remote = root.join("worker checkout");
    let work = root.join("worker work root");
    let registry = root.join("config/plangraph/hosts.json");
    let mut hosts: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    for (index, path) in [&checkout, &remote].into_iter().enumerate() {
        hosts["hosts"][index]["repos"]["plangraph"] = json!({
            "root":path,"worktrees_root":work,"remote":"origin","import_roots":[],"cache_env":{}
        });
    }
    hosts["public_repos"] = json!(["plangraph"]);
    fs::write(&registry, hosts.to_string()).unwrap();
    let encoded = URL_SAFE_NO_PAD.encode(remote.to_str().unwrap());
    let work_encoded = URL_SAFE_NO_PAD.encode(work.to_str().unwrap());
    pg_worker_core::executable_test_support::write_executable(
        fleet.root.path().join("ssh"),
        format!(
            "#!/bin/sh\ncase \" $* \" in\n  *' --work-cwd {encoded} '*) sed 's/\"work_free_bytes\":[0-9]*/\"work_free_bytes\":0/' \"$FIXTURE_FLEET/worker.json\" ;;\n  *' --work-cwd {work_encoded} '*) cat \"$FIXTURE_FLEET/worker.json\" ;;\n  *) exit 2 ;;\nesac\n"
        ),
    );
    let mut request = json!(["review", "origin", "local unavailable",
        [null, 30000, {"public_repo_ids":{"plangraph":checkout}}, false, {"worker":{}}, {}, null], checkout,
        true, {}, true, [1024, 1024]]);
    let refused = choose(&fleet, &request);
    assert!(refused[1]["host"].is_null(), "{refused}");
    assert!(
        refused[1]["reason"].as_str().unwrap().contains("work disk"),
        "{refused}"
    );
    request[4] = json!(root.join("unregistered checkout"));
    assert_eq!(choose(&fleet, &request)[1]["host"], "worker");
}

/// An unnamed seat uses the managed work root, and an unknown root is judged on the worker.
#[test]
fn seat_chooser_uses_worker_admission_disk_for_an_unnamed_checkout() {
    let fleet = Fleet::new(&["worker"]);
    fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
    let root = fleet.root.path();
    let registry = root.join("config/plangraph/hosts.json");
    let mut hosts: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    hosts["hosts"][1]["repos"]["plangraph"] = json!({
        "root":"/fixture/worker-checkout","worktrees_root":"/fixture/worktree",
        "remote":"origin","import_roots":[],"cache_env":{}
    });
    fs::write(registry, hosts.to_string()).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.join("ssh"),
        r#"#!/bin/sh
case " $* " in
  *' --seat-work-root '*)
    if [ -f "$FIXTURE_FLEET/legacy-probe" ]; then
      echo 'unknown or duplicate flag' >&2
      exit 2
    fi
    cat "$FIXTURE_FLEET/worker.json" ;;
  *) sed 's/"work_free_bytes":\([^,}]*\)/"work_free_bytes":0/' "$FIXTURE_FLEET/worker.json" ;;
esac
"#,
    );
    let request = json!(["review", "origin", "local unavailable",
        [null, 30000, {}, false, {"worker":{}}, {}, null], null,
        true, {}, true, [1024, 1024]]);
    assert_eq!(choose(&fleet, &request)[1]["host"], "worker");
    update_probe(&fleet, "worker", |probe| {
        probe["work_free_bytes"] = json!(0)
    });
    let refused = choose(&fleet, &request);
    assert!(refused[1]["host"].is_null(), "{refused}");
    assert!(refused[1]["reason"].as_str().unwrap().contains("work disk"));
    update_probe(&fleet, "worker", |probe| {
        probe["work_free_bytes"] = Value::Null;
        probe["work_drive"] = Value::Null;
        probe["work_disk_refusal"] = json!("work disk: disk_low: no eligible work mount");
    });
    let refused = choose(&fleet, &request);
    assert!(refused[1]["host"].is_null(), "{refused}");
    assert!(refused[1]["reason"]
        .as_str()
        .unwrap()
        .contains("no eligible work mount"));
    update_probe(&fleet, "worker", |probe| {
        probe["work_disk_refusal"] = Value::Null
    });
    assert_eq!(choose(&fleet, &request)[1]["host"], "worker");
    fs::write(root.join("legacy-probe"), "").unwrap();
    assert_eq!(choose(&fleet, &request)[1]["host"], "worker");
}

/// Cached writer occupancy and disk pressure leave the candidate eligible for a live probe.
#[test]
fn seat_chooser_uses_live_disk_and_writer_places() {
    let fleet = Fleet::new(&["worker"]);
    fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
    let path = fleet.root.path().join("host-ready/worker.json");
    let mut ready: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ready["live_native_writers"] = json!(10);
    ready["disk_free_gb"] = json!(0);
    fs::write(&path, ready.to_string()).unwrap();

    let request = json!(["implement", "origin", "local unavailable",
        [null, 30000, {}, false, {"worker":{}}, {}, null], null,
        false, {"run_kind":"native-codex"}, true, [1024, 1024]]);
    update_probe(&fleet, "worker", |probe| {
        probe["writer_places"] = json!(1);
        probe["writers_running"] = json!(0);
    });
    assert_eq!(choose(&fleet, &request)[1]["host"], "worker");
    assert!(!fleet.root.path().join("admission-ledger.json").exists());

    update_probe(&fleet, "worker", |probe| {
        probe["writers_running"] = json!(1)
    });
    let full = choose(&fleet, &request)[1].take();
    assert!(full["host"].is_null(), "{full}");
    assert_eq!(full["wait_for_writer_place"], true);

    update_probe(&fleet, "worker", |probe| {
        probe["writers_running"] = json!(0);
        probe["cargo_free_bytes"] = json!(0);
    });
    let disk = choose(&fleet, &request)[1].take();
    assert!(disk["host"].is_null(), "{disk}");
    assert!(disk["reason"].as_str().unwrap().contains("cargo disk"));
}

/// The next attempt can choose from the remaining routes after the launcher refuses a target.
#[test]
fn seat_chooser_respects_dispatch_refusal_on_retry() {
    let fleet = Fleet::new(&["first", "second"]);
    fleet.host("first", 0.0, 0, 0, Some(80 << 30));
    fleet.host("second", 1.0, 0, 0, Some(80 << 30));
    let mut request = json!(["review", "origin", "local unavailable",
        [null, 30000, {}, false, {"first":{},"second":{}}, {}, null],
        null, false, {}, true, [1024, 1024]]);
    assert_eq!(choose(&fleet, &request)[1]["host"], "first");
    request[3][4]["first"]["dispatch_refusal"] = json!("confirmed launch refusal");
    assert_eq!(choose(&fleet, &request)[1]["host"], "second");
}

/// A fit controller takes native writer work after the worker fills its last place.
#[test]
fn seat_chooser_uses_controller_as_native_writer_fallback() {
    let fleet = Fleet::new(&["worker"]);
    let root = fleet.root.path();
    let path = root.join("config/plangraph/hosts.json");
    let mut registry: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    registry["hosts"][0]["roles"] = json!(["orchestrate", "session"]);
    registry["hosts"][0]["warmup"]["ramp_mb"] = json!({"session":1024});
    registry["hosts"][0]["orchestration_only"] = json!(true);
    fs::write(path, registry.to_string()).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.join("pg-spawnd"),
        "#!/bin/sh\nexec cat \"$FIXTURE_FLEET/origin.json\"\n",
    );
    for host in ["origin", "worker"] {
        fleet.host(host, 0.0, 0, 0, Some(80 << 30));
        update_probe(&fleet, host, |probe| {
            probe["writers_running"] = json!(0);
            probe["writer_places"] = json!(1);
        });
    }
    let request = json!(["implement", "origin", null,
        [null, 30000, {}, false, {"worker":{}}, {}, null], null,
        true, {"run_kind":"native-codex"}, true, [1024, 1024]]);
    assert_eq!(choose(&fleet, &request)[1]["host"], "worker");
    update_probe(&fleet, "worker", |probe| {
        probe["writers_running"] = json!(1);
    });
    assert_eq!(choose(&fleet, &request)[1]["host"], "origin");
    update_probe(&fleet, "origin", |probe| {
        probe["writers_running"] = json!(1);
    });
    let refused = choose(&fleet, &request)[1].take();
    assert!(refused["host"].is_null(), "{refused}");
    assert_eq!(refused["wait_for_writer_place"], true);
}

/// Build-review previews need a worker with fresh measurements for both volumes.
#[test]
fn seat_chooser_previews_build_review_without_a_controller() {
    let fleet = Fleet::new(&["controller", "worker"]);
    let path = fleet.root.path().join("config/plangraph/hosts.json");
    let mut registry: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    registry["hosts"][1]["orchestration_only"] = json!(true);
    fs::write(path, registry.to_string()).unwrap();
    fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
    let request = json!(["review", "origin", "local unavailable",
        [null, 30000, {}, false, {"controller":{},"worker":{}}, {}, null],
        null, true, {"review_workspace":true},
        false, [1024, 1024]]);
    assert_eq!(choose(&fleet, &request)[1]["host"], "worker");
    update_probe(&fleet, "worker", |probe| {
        probe["cargo_free_bytes"] = json!(0);
    });
    let refused = choose(&fleet, &request)[1].take();
    assert!(refused["host"].is_null(), "{refused}");
    let reason = refused["reason"].as_str().unwrap();
    assert!(reason.contains("controller: review workspace requires a registered worker host"));
    assert!(reason.contains("worker: cargo disk"));
    assert!(!fleet.root.path().join("placement/decisions.jsonl").exists());
}
