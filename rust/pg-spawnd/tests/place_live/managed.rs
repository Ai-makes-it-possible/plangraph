//! Drive ownership and receipt recovery through the managed placement command.
use super::*;
use std::process::Output;

/// Try the ranked backup only for known non-starts and keep saved launch results on replay.
pub(super) fn check_retry_and_settlement(
    fleet: &Fleet,
    ledger: &Path,
    spawn: impl Fn(f64, &str) -> Output,
) {
    let root = fleet.root.path();
    fleet.host("backup", 0.0, 0, 0, Some(80 << 30));
    for (fault, expected) in [
        ("missing-checkout", "backup"),
        ("fail-staging", "backup"),
        ("refuse-start", "backup"),
        ("lose-receipt", "worker"),
        ("fail-settle", "worker"),
    ] {
        let marker = root.join(fault);
        fs::write(&marker, "").unwrap();
        let first = spawn(0.0, fault);
        let record: Value =
            serde_json::from_slice(&first.stdout).unwrap_or_else(|_| panic!("{first:?}"));
        assert_eq!(record["host"], expected, "{first:?}");
        if fault == "fail-settle" {
            assert!(first.status.success(), "{first:?}");
            assert!(
                String::from_utf8_lossy(&first.stderr).contains("fixture settlement write error")
            );
        }
        let reservation = record["placement"]["reservation_id"].as_str().unwrap();
        let reservations: Value = serde_json::from_slice(&fs::read(ledger).unwrap()).unwrap();
        assert_eq!(reservations[reservation]["reservation"]["host"], expected);
        let replayed = spawn(0.0, fault);
        let replayed: Value = serde_json::from_slice(&replayed.stdout).unwrap();
        assert_eq!(replayed["run_id"], record["run_id"]);
        fs::remove_file(marker).unwrap();
    }
    assert_eq!(
        fs::read_to_string(root.join("starts")).unwrap(),
        "worker\nbackup\nbackup\nbackup\nworker\nworker\n"
    );
}

/// Identify the same dispatch without requiring the child's registry discovery environment.
#[cfg(target_os = "linux")]
fn admit(fleet: &Fleet, registry: &Path, pid: &str) -> Value {
    use std::{io::Write, process::Stdio};
    let mut child = fleet
        .command(&["place", "--live", "--managed"])
        .arg(fleet.root.path())
        .args(["admit", pid])
        .arg(registry)
        .env_remove("XDG_CONFIG_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!(["check", "origin", "origin excluded", {"worker":null},
        null, false, {"title":"fixture check"}, null]);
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

/// Recover a pre-dispatch crash and reconcile a failed, PID-less check after dispatch.
#[test]
#[cfg(target_os = "linux")]
fn managed_reclaims_dead_owners_and_replays_failed_checks() {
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
    let armed = fleet
        .command(&["place", "--live", "--managed"])
        .arg(root)
        .args(["arm", &replacement_pid, id])
        .output()
        .unwrap();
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
        "run_kind":"check", "status":"failed", "placement":{"reservation_id":id}})
        .to_string(),
    )
    .unwrap();
    let replay = admit(&fleet, &registry, &current_pid);
    assert_eq!(replay["receipt"]["run_id"], "run-check", "{replay}");
    assert_eq!(replay["receipt"]["status"], "failed", "{replay}");
    assert_eq!(replay["receipt"]["_placement_replay"], true);
    let saved: Value = serde_json::from_slice(&fs::read(marker).unwrap()).unwrap();
    assert_eq!(saved["run_id"], "run-check");
}
