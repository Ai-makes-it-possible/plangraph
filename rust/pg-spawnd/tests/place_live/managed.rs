//! Drive ownership and receipt recovery through the managed placement command.
use super::*;
use std::process::Output;

#[test]
#[cfg(target_os = "linux")]
fn managed_local_spawn_forwards_the_reservation_to_its_supervisor() {
    let (fleet, repo) = local_fleet();
    let root = fleet.root.path();
    pg_worker_core::executable_test_support::write_executable(
        root.join("pg-spawnd"),
        r#"#!/bin/sh
case "$1" in
  probe) exec cat "$FIXTURE_FLEET/origin.json" ;;
  host)
    if [ "$2" = build-target ]; then
      printf '{"schema":1,"primary":"%s/cargo","mount":null,"device":null,"inode":null,"samples":[],"skipped":[],"free_bytes":null,"total_bytes":null}\n' "$FIXTURE_FLEET"
      exit 0
    fi ;;
  check)
    printf 'started\n' >> "$FIXTURE_FLEET/starts"
    printf '%s\n' '{"run_kind":"check","status":"completed","exit_code":0}'
    exit 0 ;;
esac
exec "$FIXTURE_FLEET/real-spawnd" "$@"
"#,
    );
    pg_worker_core::executable_test_support::write_executable(
        root.join("plangraph"),
        "#!/bin/sh\nexit 0\n",
    );
    let card = json!({"repo":repo, "title":"local managed check"}).to_string();
    let mut command = compatibility_command(&fleet);
    let output = command
        .current_dir(&repo)
        .env("PLANGRAPH_SUPERVISOR_SCOPE", "0")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .args(["-c", LOCAL_SPAWN, "--state"])
        .arg(root)
        .args([
            "spawn", "--json", "--wait", "10", "--card", &card, "--role", "check",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let record: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(record["status"], "completed", "{record}");
    assert!(record["supervisor_pid"].as_u64().is_some(), "{record}");
    let replay = command.output().unwrap();
    assert!(replay.status.success(), "{replay:?}");
    let replay: Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay["run_id"], record["run_id"]);
    assert_eq!(
        fs::read_to_string(root.join("starts")).unwrap(),
        "started\n"
    );
    let reservations: Value =
        serde_json::from_slice(&fs::read(root.join("admission-ledger.json")).unwrap()).unwrap();
    assert_eq!(reservations.as_object().unwrap().len(), 1, "{reservations}");
    let id = record["placement"]["reservation_id"].as_str().unwrap();
    assert_eq!(reservations[id]["reservation"]["host"], "origin");
}

#[cfg(target_os = "linux")]
fn local_fleet() -> (Fleet, std::path::PathBuf) {
    let fleet = Fleet::new(&[]);
    let root = fleet.root.path();
    let repo = root.join("checkout");
    fs::create_dir(&repo).unwrap();
    let registry = root.join("config/plangraph/hosts.json");
    let mut hosts: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    let python = test_python::command();
    hosts["hosts"][0]["repos"]["plangraph"] = json!({
        "root":repo, "worktrees_root":root.join("work"), "remote":"origin",
        "import_roots":[], "cache_env":{}, "python":Path::new(python.get_program())
    });
    fs::write(registry, hosts.to_string()).unwrap();
    fleet.host("origin", 0.0, 0, 0, Some(80 << 30));
    let probe = root.join("origin.json");
    let mut reading: Value = serde_json::from_slice(&fs::read(&probe).unwrap()).unwrap();
    reading["writer_places"] = json!(8);
    reading["writers_running"] = json!(0);
    fs::write(probe, reading.to_string()).unwrap();
    std::os::unix::fs::symlink(spawnd_env::spawnd_binary(), root.join("real-spawnd")).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.join("pg-spawnd"),
        "#!/bin/sh\nif [ \"$1\" = probe ]; then exec cat \"$FIXTURE_FLEET/origin.json\"; fi\nexec \"$FIXTURE_FLEET/real-spawnd\" \"$@\"\n",
    );
    (fleet, repo)
}

#[cfg(target_os = "linux")]
fn compatibility_command(fleet: &Fleet) -> Command {
    let root = fleet.root.path();
    // Bound idle polling in the fixture so thread completion is observed in sandboxes
    // where asyncio's socketpair cannot wake the selector.
    fs::write(
        root.join("sitecustomize.py"),
        r#"
import asyncio
import selectors

class FixtureSelector(selectors.DefaultSelector):
    def select(self, timeout=None):
        return super().select(0.05 if timeout is None else min(timeout, 0.05))

class FixturePolicy(asyncio.DefaultEventLoopPolicy):
    def new_event_loop(self):
        return asyncio.SelectorEventLoop(FixtureSelector())

asyncio.set_event_loop_policy(FixturePolicy())
"#,
    )
    .unwrap();
    let mut command = test_python::command();
    let source = command
        .get_envs()
        .find(|(key, _)| *key == "PYTHONPATH")
        .and_then(|(_, value)| value)
        .unwrap();
    let paths = std::env::join_paths([root.as_os_str(), source]).unwrap();
    test_python::copy_command_env(&fleet.command(&[]), &mut command);
    command
        .env("PYTHONPATH", paths)
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET")
        .env_remove("CARGO_MANIFEST_DIR")
        .env_remove("PG_JAIL_BIN");
    command
}

#[cfg(target_os = "linux")]
const LOCAL_SPAWN: &str = r#"
from contextlib import nullcontext
from pathlib import Path
from unittest.mock import patch
import faulthandler
import plangraph
from plangraph.spawner import cli, host_ready
from plangraph.spawner.service import SpawnService

faulthandler.dump_traceback_later(20, exit=True)
tree = {"tree_path": str(Path(plangraph.__file__).resolve().parents[2])}
with patch.object(cli, "live_runner", return_value=True), \
     patch.object(SpawnService, "code_tree", return_value=nullcontext(tree)), \
     patch.object(host_ready, "local_disk_admission", return_value=(None, None)):
    raise SystemExit(cli.main())
"#;

#[test]
#[cfg(target_os = "linux")]
fn managed_forwarded_writer_rechecks_live_cpu_after_every_queue_wake() {
    use std::{io::Write, process::Stdio};
    let (fleet, repo) = local_fleet();
    let root = fleet.root.path();
    let high = root.join("origin.json");
    let mut reading: Value = serde_json::from_slice(&fs::read(&high).unwrap()).unwrap();
    fs::write(root.join("unloaded.json"), reading.to_string()).unwrap();
    reading["load1"] = json!(48.0);
    reading["load5"] = json!(48.0);
    fs::write(high, reading.to_string()).unwrap();
    let mut command = compatibility_command(&fleet);
    let mut child = command
        .current_dir(&repo)
        .env("PLANGRAPH_PLACED_HOST", "origin")
        .env("PLANGRAPH_ADMISSION_WAIT_S", "10")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .args(["-c", FORWARDED_WRITER])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"state":root, "role":"implement", "prompt":"fixture writer",
               "card":{"repo":repo,"run_kind":"native-codex","title":"forwarded writer"}})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(root.join("starts")).unwrap(), "2\n");
    assert!(!root.join("legacy-chooser").exists());
}

#[cfg(target_os = "linux")]
const FORWARDED_WRITER: &str = r#"
import faulthandler
import os
from pathlib import Path
from unittest.mock import patch
from plangraph.spawner import cli, host_ready, overflow, seat_spawn

faulthandler.dump_traceback_later(20, exit=True)
root = Path(os.environ["FIXTURE_FLEET"])
wakes = 0

def disk(*args, **kwargs):
    return None, "disk_low: fixture cleanup" if wakes == 0 else None

def wake(_delay):
    global wakes
    assert not (root / "starts").exists()
    wakes += 1
    if wakes == 2:
        (root / "unloaded.json").replace(root / "origin.json")
    assert wakes <= 2

old = overflow.decide
def legacy(*args, **kwargs):
    (root / "legacy-chooser").touch()
    return old(*args, **kwargs)

async def start(service, card, options):
    with (root / "starts").open("a") as marker:
        print(wakes, file=marker)
    record = dict(run_id="run-started", role="implement", status="completed", exit_code=0)
    service._save(record)
    return record

with patch.object(host_ready, "local_disk_admission", side_effect=disk), \
     patch.object(seat_spawn, "resources", return_value=(4, 30000)), \
     patch.object(seat_spawn, "_sleep", side_effect=wake), \
     patch.object(overflow, "decide", side_effect=legacy), \
     patch.object(overflow, "native_queue_card", side_effect=lambda service, card, options: card), \
     patch.object(overflow, "native_spawn", side_effect=start):
    raise SystemExit(cli.main(["--supervise"]))
"#;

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
    let request = json!(["check", "origin", "origin excluded", {"worker":null},
        null, false, {"title":"fixture check"}, null]);
    admit_request(fleet, registry, pid, &request)
}

#[cfg(target_os = "linux")]
fn admit_request(fleet: &Fleet, registry: &Path, pid: &str, request: &Value) -> Value {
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

#[cfg(target_os = "linux")]
fn update(fleet: &Fleet, operation: &str, pid: &str, id: &str) -> Output {
    fleet
        .command(&["place", "--live", "--managed"])
        .arg(fleet.root.path())
        .args([operation, pid, id])
        .output()
        .unwrap()
}

#[cfg(target_os = "linux")]
fn verify_native_non_start(status: &str) {
    let (fleet, _) = local_fleet();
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
    let armed = update(&fleet, "arm", &old_pid, id);
    assert!(armed.status.success(), "{armed:?}");
    let stranger = update(&fleet, "arm", &new_pid, id);
    assert!(!stranger.status.success(), "{stranger:?}");

    let run = root.join("runs/run-native");
    fs::create_dir_all(&run).unwrap();
    let record_path = run.join("record.json");
    let record = json!({"run_id":"run-native", "role":"implement", "run_kind":"native-codex",
        "status":status, "placement":{"reservation_id":id,
            "reservation_attempt":first["reservation_attempt"]}});
    fs::write(&record_path, record.to_string()).unwrap();
    let while_owned = admit_request(&fleet, &registry, &new_pid, &request);
    let settled = (status == "failed").then(|| update(&fleet, "settle", &old_pid, id));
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

    let armed = update(&fleet, "arm", &new_pid, id);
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
        "run_kind":"check", "status":"failed", "placement":{"reservation_id":id,
            "reservation_attempt":takeover["reservation_attempt"]}})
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
