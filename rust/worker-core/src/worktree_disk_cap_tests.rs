use super::{disk_bridge, disk_bridge_after};
use crate::cargo_build_target::{Placement, BUILD_MOUNTS, PIN_ENV};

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
    // A start reads the stored size, so the over-cap target is measured before it.
    let measured = |root: &std::path::Path| {
        let target = root.join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("artifact"), [b'x'; 4096]).unwrap();
        crate::cargo_size::record(&target).unwrap();
    };
    let result = disk_bridge_after(
        measured,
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
    );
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

#[test]
fn below_the_disk_floor_no_unmeasured_cache_refuses_before_the_cleanup() {
    let result = disk_bridge(
        r#"
import json, sys
from pathlib import Path
from types import SimpleNamespace
from plangraph.spawner import host_ready as h

target = h.shared_cargo_target()
target.mkdir()
(target.with_name(target.name + '-pool') / 'slot-1').mkdir(parents=True)
turns = []
h.disk_free_gb = lambda path: 1
h._cleanup_before_disk_refusal = lambda worktree, service: turns.append(1)
service = SimpleNamespace(state=None, ps=lambda: {'runs': []})
reason = h.local_disk_refusal(Path(sys.argv[1]) / 'checkout', service)
print(json.dumps([len(turns), reason]))
"#,
    );
    assert!(result[0].as_u64().unwrap() >= 1, "{result}");
    assert!(
        result[1].as_str().unwrap().starts_with("disk_low:"),
        "{result}"
    );
}

#[test]
fn the_cap_binds_every_cache_once_the_cleanup_restores_the_floor() {
    let measured = |root: &std::path::Path| {
        for cache in ["target", "target-pool/slot-1"] {
            let cache = root.join(cache);
            std::fs::create_dir_all(&cache).unwrap();
            std::fs::write(cache.join("artifact"), [b'x'; 4096]).unwrap();
            crate::cargo_size::record(&cache).unwrap();
        }
    };
    let result = disk_bridge_after(
        measured,
        "",
        r#"
import json, os, sys
from pathlib import Path
from types import SimpleNamespace
from plangraph.spawner import host_ready as h

root = Path(sys.argv[1])
os.environ['PLANGRAPH_CARGO_TARGET_CAP_GB'] = '0.000001'
free = [1]
h.disk_free_gb = lambda path: free[0]
h._cleanup_before_disk_refusal = lambda worktree, service: free.__setitem__(0, 100)
service = SimpleNamespace(state=None, ps=lambda: {'runs': []})
reason = h.local_disk_refusal(root / 'checkout', service)
print(json.dumps([reason, (root / 'target').exists(), (root / 'target-pool/slot-1').exists()]))
"#,
    );
    assert_eq!(result, serde_json::json!([null, false, false]));
}

#[test]
fn the_monitor_continues_only_on_the_unmeasured_exit_code() {
    let result = disk_bridge(
        r#"
import json, subprocess
from plangraph.spawner import host_ready as h

h.shared_cargo_target().mkdir()
h.disk_free_gb = lambda path: 100
real, failure = subprocess.run, []
def run(command, **kwargs):
    if 'cargo-size' in command:
        raise failure[-1]
    return real(command, **kwargs)
subprocess.run = run
failure.append(subprocess.CalledProcessError(75, ['pg-spawnd'], 'disk_low: any words'))
unmeasured = h.running_disk_refusal('.')
failure.append(subprocess.TimeoutExpired(['pg-spawnd', '/not measured yet'], 45))
timed_out = h.running_disk_refusal('.')
print(json.dumps([unmeasured, timed_out]))
"#,
    );
    assert!(result[0].is_null(), "{result}");
    assert!(
        result[1].as_str().unwrap().starts_with("disk_low:"),
        "{result}"
    );
}
