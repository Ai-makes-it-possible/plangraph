//! Exercise dispatch recovery and attempt ownership through the CLI.
use super::*;

/// Identify the same dispatch without requiring the child's registry discovery environment.
#[cfg(target_os = "linux")]
fn admit(fleet: &Fleet, registry: &Path, pid: &str) -> Value {
    let request = json!(["check", "origin", "origin excluded", {"worker":null},
        null, false, {"title":"fixture check"}, null]);
    admit_request(fleet, registry, pid, &request)
}

#[cfg(target_os = "linux")]
fn update(fleet: &Fleet, operation: &str, pid: &str, admission: &Value) -> Output {
    fleet
        .command(&["place", "--live", "--managed"])
        .arg(fleet.root.path())
        .args([
            operation,
            pid,
            admission["reservation_id"].as_str().unwrap(),
            admission["reservation_attempt"].as_str().unwrap(),
        ])
        .output()
        .unwrap()
}

#[cfg(target_os = "linux")]
fn verify_native_non_start(status: &str) {
    let (fleet, _) = local_fleet(&[]);
    let root = fleet.root.path();
    let registry = root.join("config/plangraph/hosts.json");
    let request = json!(["implement", "origin", null, {}, null, false, {"title":"native"}, null]);
    let mut old = Command::new("sleep").arg("30").spawn().unwrap();
    let old_pid = old.id().to_string();
    let new_pid = std::process::id().to_string();
    let first = admit_request(&fleet, &registry, &old_pid, &request);
    let id = first["reservation_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{first}"));
    let armed = update(&fleet, "arm", &old_pid, &first);
    assert!(armed.status.success(), "{armed:?}");
    let stranger = update(&fleet, "arm", &new_pid, &first);
    assert!(!stranger.status.success(), "{stranger:?}");

    let run = root.join("runs/run-native");
    fs::create_dir_all(&run).unwrap();
    let record_path = run.join("record.json");
    let record = json!({"run_id":"run-native", "role":"implement", "run_kind":"native-codex",
        "status":status, "placement":{"reservation_id":id,
            "reservation_attempt":first["reservation_attempt"]}});
    fs::write(&record_path, record.to_string()).unwrap();
    let while_owned = admit_request(&fleet, &registry, &new_pid, &request);
    let settled = (status == "failed").then(|| update(&fleet, "settle", &old_pid, &first));
    old.kill().unwrap();
    old.wait().unwrap();
    if let Some(settled) = settled {
        assert!(settled.status.success(), "{settled:?}");
    }
    assert!(
        while_owned["receipt"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("dispatch ownership")),
        "{while_owned}"
    );

    let retry = admit_request(&fleet, &registry, &new_pid, &request);
    assert_eq!(retry["reservation_id"], id, "{retry}");
    assert_ne!(retry["reservation_attempt"], first["reservation_attempt"]);
    let duplicate = admit_request(&fleet, &registry, &new_pid, &request);
    assert!(duplicate["receipt"]["reason"]
        .as_str()
        .unwrap()
        .contains("dispatch ownership"));
    let reservations: Value =
        serde_json::from_slice(&fs::read(root.join("admission-ledger.json")).unwrap()).unwrap();
    assert_eq!(reservations.as_object().unwrap().len(), 1, "{reservations}");

    let armed = update(&fleet, "arm", &new_pid, &retry);
    assert!(armed.status.success(), "{armed:?}");
    let stale_request = run.join("native-request.json");
    fs::write(
        &stale_request,
        json!({"record":record,"record_path":record_path,"card":{}}).to_string(),
    )
    .unwrap();
    let late_child = fleet
        .command(&["native-writer"])
        .arg(stale_request)
        .output()
        .unwrap();
    assert!(!late_child.status.success(), "{late_child:?}");
    assert!(
        String::from_utf8_lossy(&late_child.stderr)
            .contains("managed native dispatch ownership changed"),
        "{late_child:?}"
    );
}

#[test]
#[cfg(target_os = "linux")]
fn managed_releases_a_failed_native_creation_without_a_pid() {
    verify_native_non_start("failed");
}

#[test]
#[cfg(target_os = "linux")]
fn managed_reclaims_a_native_run_saved_before_its_owner_died() {
    verify_native_non_start("running");
}

/// Recover a pre-dispatch crash and start a fresh attempt after a failed check.
#[test]
#[cfg(target_os = "linux")]
fn managed_reclaims_dead_owners_and_retries_failed_checks() {
    let fleet = Fleet::new(&["worker"]);
    let root = fleet.root.path();
    let registry = root.join("named-registry.json");
    fs::rename(root.join("config/plangraph/hosts.json"), &registry).unwrap();
    fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
    let probe = root.join("worker.json");
    let mut reading: Value = serde_json::from_slice(&fs::read(&probe).unwrap()).unwrap();
    reading["writer_places"] = json!(8);
    reading["writers_running"] = json!(0);
    fs::write(probe, reading.to_string()).unwrap();

    let mut prior = Command::new("sleep").arg("60").spawn().unwrap();
    let prior_pid = prior.id().to_string();
    let current_pid = std::process::id().to_string();
    let first = admit(&fleet, &registry, &prior_pid);
    let id = first["reservation_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{first}"));
    let marker = root.join("placement/managed").join(format!("{id}.json"));
    let pending: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    assert_eq!(pending["owner"]["pid"], prior.id());
    assert!(pending["owner"]["start"].as_u64().is_some());
    assert!(admit(&fleet, &registry, &current_pid)["receipt"]["reason"]
        .as_str()
        .unwrap()
        .contains("dispatch ownership"));
    prior.kill().unwrap();
    prior.wait().unwrap();

    let mut replacement = Command::new("sleep").arg("60").spawn().unwrap();
    let replacement_pid = replacement.id().to_string();
    let takeover = admit(&fleet, &registry, &replacement_pid);
    assert_eq!(takeover["reservation_id"], id, "{takeover}");
    let armed = update(&fleet, "arm", &replacement_pid, &takeover);
    assert!(armed.status.success(), "{armed:?}");
    replacement.kill().unwrap();
    replacement.wait().unwrap();
    let uncertain = admit(&fleet, &registry, &current_pid);
    assert!(uncertain["receipt"]["reason"]
        .as_str()
        .unwrap()
        .contains("dispatch ownership"));

    let run = root.join("runs/run-check");
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("record.json"),
        json!({"run_id":"run-check", "role":"check",
        "run_kind":"check", "status":"failed", "placement":{"reservation_id":id,
            "reservation_attempt":takeover["reservation_attempt"]}})
        .to_string(),
    )
    .unwrap();
    let retry = admit(&fleet, &registry, &current_pid);
    assert_eq!(retry["reservation_id"], id, "{retry}");
    assert_ne!(
        retry["reservation_attempt"],
        takeover["reservation_attempt"]
    );
}

/// A reachable target can fence a delivery that never entered its launcher.
#[test]
fn managed_recovers_remote_absence_and_fences_late_delivery() {
    let fleet = Fleet::new(&["worker"]);
    let target = Fleet::new(&[]);
    let root = fleet.root.path();
    let target_root = target.root.path();
    let registry = root.join("config/plangraph/hosts.json");
    let target_registry = target_root.join("config/plangraph/hosts.json");
    let mut hosts: Value = serde_json::from_slice(&fs::read(&target_registry).unwrap()).unwrap();
    hosts["self"] = json!("worker");
    hosts["hosts"][0]["id"] = json!("worker");
    hosts["hosts"][0]["state_dir"] = json!(target_root);
    fs::write(&target_registry, hosts.to_string()).unwrap();
    fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
    std::os::unix::fs::symlink(target_root, root.join("target")).unwrap();
    std::os::unix::fs::symlink(spawnd_env::spawnd_binary(), root.join("real-spawnd")).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.join("ssh"),
        r#"#!/bin/sh
for id do :; done
case "$id" in
  worker) exec cat "$FIXTURE_FLEET/worker.json" ;;
  run-*) HOME="$FIXTURE_FLEET/target" XDG_CONFIG_HOME="$FIXTURE_FLEET/target/config" PLANGRAPH_SPAWN_STATE="$FIXTURE_FLEET/target" exec "$FIXTURE_FLEET/real-spawnd" place --managed-target status "$id" ;;
esac
"#,
    );
    let mut owner = Command::new("sleep").arg("60").spawn().unwrap();
    let owner_pid = owner.id().to_string();
    let new_pid = std::process::id().to_string();
    let first = admit(&fleet, &registry, &owner_pid);
    let armed = update(&fleet, "arm", &owner_pid, &first);
    assert!(armed.status.success(), "{armed:?}");
    let open = admit(&fleet, &registry, &new_pid);
    assert!(open["receipt"]["reason"]
        .as_str()
        .unwrap()
        .contains("dispatch ownership"));
    owner.kill().unwrap();
    owner.wait().unwrap();

    let retry = admit(&fleet, &registry, &new_pid);
    assert_eq!(retry["host"], "worker", "{retry}");
    assert_ne!(retry["reservation_attempt"], first["reservation_attempt"]);
    let late = target
        .command(&[
            "place",
            "--managed-target",
            "start",
            first["reservation_attempt"].as_str().unwrap(),
            "true",
        ])
        .output()
        .unwrap();
    assert!(!late.status.success(), "{late:?}");
    assert!(String::from_utf8_lossy(&late.stderr).contains("already entered or fenced"));
}

/// Durable run evidence pins a recovered attempt even when its target journal is missing.
#[test]
fn target_recovers_a_run_with_a_missing_dispatch_journal() {
    let fleet = Fleet::new(&[]);
    let root = fleet.root.path().join("registry-state");
    let run = root.join("runs/run-active");
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("record.json"),
        json!({
            "run_id":"run-active", "status":"running", "role":"review",
            "placement":{"dispatch_attempt":"run-delivery"}
        })
        .to_string(),
    )
    .unwrap();
    let status =
        choice(&mut fleet.command(&["place", "--managed-target", "status", "run-delivery"]));
    assert_eq!(status[1]["Run"]["run_id"], "run-active", "{status}");
    let duplicate = fleet
        .command(&["place", "--managed-target", "start", "run-delivery", "true"])
        .output()
        .unwrap();
    assert!(!duplicate.status.success(), "{duplicate:?}");
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("already entered or fenced"));
}

/// The compatibility launcher passes every remote-first health refusal to live placement.
#[test]
fn managed_remote_first_applies_all_local_health_limits() {
    let (fleet, repo) = local_fleet(&[]);
    let output = compatibility_command(&fleet)
        .current_dir(repo)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .args([
            "-c",
            r#"
import json
import os
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from plangraph.spawner import host_ready, overflow, seat_spawn

def unavailable():
    raise OSError('fixture swap unavailable')

state = Path(os.environ['FIXTURE_FLEET'])
service = SimpleNamespace(state=state, runner=SimpleNamespace(default_cwd=str(Path.cwd())))
for reason, memory, swap in [
    ('local_min_available_mb', 4095, lambda: 0),
    ('local_swap_unavailable', 30000, unavailable),
    ('local_max_swap_used_pct', 30000, lambda: 91),
]:
    with patch.object(overflow, 'local_development_refused', return_value=True), \
         patch.object(overflow, 'swap_used_pct', side_effect=swap), \
         patch.object(host_ready, 'local_disk_admission', return_value=(None, None)), \
         patch.object(seat_spawn, 'resources', return_value=(0, memory)):
        result = seat_spawn.admit(service, {'role': 'check'}, card={'title': reason})
        assert result['status'] == 'refused' and reason in result['reason'], result
        assert result['placement']['host'] is None, result
assert not (state / 'admission-ledger.json').exists()
"#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}
