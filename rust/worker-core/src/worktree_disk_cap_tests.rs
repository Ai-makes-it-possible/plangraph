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
    measured_cache(root.path(), "target");
    measured_cache(root.path(), "target-pool/slot-1");
    let result = admit_over_cap(root.path(), statuses);
    assert_eq!(result["reclaimed"], true);
    // The extra caches stay under the same cap.
    assert!(!root.path().join("target-pool/slot-1").exists());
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

/// A start reads the stored size, so an over-cap cache is measured before it.
fn measured_cache(root: &Path, name: &str) {
    let cache = root.join(name);
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("artifact"), [b'x'; 4096]).unwrap();
    crate::cargo_size::publish(&root.join("state"), &cache, &|| true).unwrap();
}

/// One admission with dead runs of `statuses`, a cap below the target and 41 GB free.
fn admit_over_cap(root: &Path, statuses: &str) -> serde_json::Value {
    disk_bridge_at(
        root,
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

/// A walk that fails during the reclaim keeps the target and refuses with its own reason.
#[cfg(unix)]
#[test]
fn a_failed_reclaim_walk_refuses_disk_low_with_its_reason() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    measured_cache(root.path(), "target");
    let closed = root.path().join("target/closed");
    fs::create_dir(&closed).unwrap();
    let open = fs::metadata(&closed).unwrap().permissions();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();

    let result = admit_over_cap(root.path(), "timed_out");

    fs::set_permissions(&closed, open).unwrap();
    let refusal = result["refusal"].as_str().unwrap();
    assert!(
        refusal.starts_with("disk_low: ") && refusal.contains("nothing is deleted"),
        "{refusal}"
    );
    assert!(root.path().join("target/artifact").exists());
}

/// An over-cap extra cache whose reset is refused does not let the admission pass.
#[cfg(unix)]
#[test]
fn a_refused_reset_of_an_extra_cache_refuses_disk_low() {
    let root = tempfile::tempdir().unwrap();
    measured_cache(root.path(), "target-pool/slot-1");
    let record = fs::read_dir(root.path().join("state/cargo-size"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|kind| kind == "json"))
        .unwrap();
    let _held = crate::cargo_cache::try_exclusive_lease(&record)
        .unwrap()
        .unwrap();

    let result = admit_over_cap(root.path(), "timed_out");

    let refusal = result["refusal"].as_str().unwrap_or_default();
    assert!(
        refusal.starts_with("disk_low: ") && refusal.contains("not reset"),
        "{result}"
    );
    assert!(root.path().join("target-pool/slot-1/artifact").exists());
}
