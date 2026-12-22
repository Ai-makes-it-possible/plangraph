use super::disk_bridge_at;
use crate::cargo_build_target::{Placement, BUILD_MOUNTS, PIN_ENV};
use std::{fs, path::Path};

#[test]
fn disk_fixture_ignores_inherited_cargo_placement() {
    let root = tempfile::tempdir().unwrap();
    let occupied = root.path().join("occupied");
    std::fs::create_dir(&occupied).unwrap();
    let sentinel = occupied.join("sentinel");
    std::fs::write(&sentinel, b"keep").unwrap();
    let pin = serde_json::to_string(&Placement::legacy(occupied)).unwrap();

    const SELECTOR: &str =
        "worktree::disk::tests::cap::cap_cleanup_ignores_dead_records_and_ps_marks_dead_running_record_stale";
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", SELECTOR, "--color", "never"])
        .env(PIN_ENV, pin)
        .env(BUILD_MOUNTS, root.path().join("unavailable-mount"))
        .output()
        .unwrap();

    assert_eq!(std::fs::read(sentinel).unwrap(), b"keep");
    assert!(!root.path().join("occupied.plangraph-lock").exists());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(&format!("test {SELECTOR} ... ok")),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn cap_cleanup_ignores_dead_records_and_ps_marks_dead_running_record_stale() {
    // No process-liveness proof exists off Unix (run_pids_dead), so a `running` record is
    // never dead there and keeps the cache busy; `timed_out` and `stalled` need no proof.
    let statuses = if cfg!(unix) {
        "timed_out,stalled,running"
    } else {
        "timed_out,stalled"
    };
    let root = tempfile::tempdir().unwrap();
    measured_target(root.path());
    let result = admit_over_cap(root.path(), &[], statuses);
    assert_eq!(result["reclaimed"], true);
    assert!(result["refusal"].is_null(), "{result}");
    let running = result["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["status"] == "running");
    if cfg!(unix) {
        assert_eq!(running.unwrap()["stale"], true);
    } else {
        assert!(running.is_none());
    }
}

/// A start reads the stored size, so the over-cap target is measured before it.
fn measured_target(root: &Path) {
    let target = root.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("artifact"), [b'x'; 4096]).unwrap();
    crate::cargo_size::record(&target).unwrap();
}

/// One admission with dead runs of `statuses`, a cap below the target and 41 GB free.
fn admit_over_cap(root: &Path, env: &[(&str, &str)], statuses: &str) -> serde_json::Value {
    disk_bridge_at(
        root,
        env,
        statuses,
        r#"
import json, os, subprocess, sys
from pathlib import Path
from plangraph.spawner import host_ready as h
from plangraph.spawner.service import SpawnService
from types import SimpleNamespace

root = Path(sys.argv[1])
dead = subprocess.Popen([sys.executable, '-c', 'pass'])
dead.wait()
records = [dict(status=status, pid=dead.pid, run_id=f'run-{index}') for index, status in enumerate(sys.argv[2].split(','))]
service = SpawnService(state=root / 'state')
for record in records:
    service._save(record)
target = h.shared_cargo_target()
assert target.resolve() == (root / 'target').resolve(), target
os.environ['PLANGRAPH_CARGO_TARGET_CAP_GB'] = '0.000001'
h.disk_free_gb = lambda path: 41
print(json.dumps(dict(runs=service.ps()['runs'], refusal=h.local_disk_refusal(root / 'checkout', service), reclaimed=not target.exists())))
"#,
    )
}

#[test]
fn an_admission_below_the_floor_cleans_once_and_raises_the_alarm() {
    // An unmeasured cache that the cleanup cannot take must not answer for the floor.
    for unmeasured_slot in [false, true] {
        let root = tempfile::tempdir().unwrap();
        measured_target(root.path());
        let checkout = root.path().join("checkout");
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&checkout)
            .status()
            .unwrap()
            .success());
        let slot = root.path().join("target-pool/slot-1");
        let _building = unmeasured_slot.then(|| {
            fs::create_dir_all(&slot).unwrap();
            crate::cargo_cache::try_shared_lease(&slot)
                .unwrap()
                .unwrap()
        });
        let trace = root.path().join("git-trace");

        let result = admit_over_cap(
            root.path(),
            &[
                ("PLANGRAPH_DISK_FLOOR_GB", "100"),
                ("PLANGRAPH_CARGO_CLEANUP_WAIT_S", "0"),
                ("GIT_TRACE", trace.to_str().unwrap()),
            ],
            "timed_out",
        );

        assert_eq!(
            result["refusal"], "disk_low: free 41.00 GB, floor 100 GB",
            "{result}"
        );
        assert!(root.path().join("state/disk-hygiene.json").is_file());
        // Each cleanup lists the checkout's worktrees once.
        let cleanups = fs::read_to_string(&trace)
            .unwrap()
            .matches("built-in: git worktree list")
            .count();
        assert_eq!(cleanups, 1, "unmeasured slot: {unmeasured_slot}");
    }
}
