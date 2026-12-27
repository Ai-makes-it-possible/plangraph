//! Shared placement scenarios for the binary and integration test entry points.
use crate::build_host;
use pg_worker_core::cargo_build_target::{Placement, PIN_ENV};
use serde_json::json;
use std::{env, path::Path, process::Command};

/// Preview placement against the checkout's policy binary and a fixed fixture host.
pub(super) fn check(mut command: Command, root: &Path) {
    let test_name = module_path!().split_once("::").unwrap().1;
    let hardware_command = json!([
        env::current_exe().unwrap(),
        "--exact",
        format!("{test_name}::emit_hardware"),
        "--nocapture"
    ]);
    let host = tempfile::tempdir().unwrap();
    let mount = host.path().join("mount");
    let mounted = cfg!(all(target_os = "linux", debug_assertions));
    build_host::configure(
        &mut command,
        host.path(),
        "primary",
        mounted.then_some(mount.as_path()),
    );
    if !mounted {
        let pin = Placement::legacy(host.path().canonicalize().unwrap().join("cargo-target"));
        command.env(PIN_ENV, serde_json::to_string(&pin).unwrap());
    }
    let output = command
        .current_dir(root)
        .env("HOME", host.path())
        .env("PYTHONPATH", root.join("src"))
        // Preview a new placement even when the parent writer was already placed.
        .env_remove("PLANGRAPH_PLACED_HOST")
        .env_remove("PG_JAIL_BIN")
        .env("FIXTURE_HARDWARE_CMD", hardware_command.to_string())
        .env("PG_TEST_PLACEMENT_HARDWARE", "1")
        .args(["-c", SCENARIOS])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Supply hardware for one writer place regardless of the runner's CPU or RAM.
#[test]
fn emit_hardware() {
    if env::var_os("PG_TEST_PLACEMENT_HARDWARE").is_none() {
        return;
    }
    println!("{}", json!([8, 12 * 1024]));
    std::process::exit(0);
}

const SCENARIOS: &str = r#"
from unittest.mock import patch
from pathlib import Path
from types import SimpleNamespace
from plangraph.spawner import seat_spawn as s, overflow as o, host_ready as h
row = dict(ssh='other', ok=True, fresh=True, live_runs=0, mem_available_mb=17000, role_mb=2048, floor_mb=3000, disk_free_gb=6, sandbox_ok=True)
opts = dict(card={}, prompt='brief')
card = dict(run_kind='native-codex', base_ref='refs/heads/main')
# The build-target helper needs a registry. The legacy overflow preview uses its own evidence.
hardware = o.json.loads(o.subprocess.check_output(o.json.loads(o.os.environ['FIXTURE_HARDWARE_CMD'])).splitlines()[-1])
with (
    patch.object(o, 'config_dir', return_value=Path.home() / 'no-spawner-registry'),
    patch.object(o, 'registry_caps', return_value={'self':'primary','hosts':[]}),
    patch.object(o, 'local_writer_hardware', return_value=hardware),
    patch.object(o, 'local_limits', return_value=(2048,3000)),
    patch.object(s, 'resources', return_value=(0,1000)),
    patch.object(o, 'ready_records', return_value={'other':row}),
    patch.object(o, 'repos_public', return_value=True),
    patch.object(h, 'cargo_target_size_gb', return_value=0.0),
    patch('shutil.disk_usage', return_value=SimpleNamespace(free=20 << 30, total=40 << 30)),
):
    placed = s.admit(SimpleNamespace(runner=SimpleNamespace(), state=Path('/nonexistent-state'), ps=lambda: {'runs': []}), opts, card=card, preview=True)
    assert placed['host'] == 'other', placed
    row['disk_free_gb'] = 4
    refused = s.admit(SimpleNamespace(runner=SimpleNamespace(), state=Path('/nonexistent-state'), ps=lambda: {'runs': []}), opts, card=card, preview=True)
    assert refused['host'] != 'other', refused
    row.update(disk_free_gb=6)
    row.pop('refusal', None)
    card['repo'] = '/nonexistent-controller-repo'
    with patch.object(o, 'placement_policy', return_value=('primary',True)), patch('shutil.disk_usage', side_effect=FileNotFoundError):
        placed = s.admit(SimpleNamespace(runner=SimpleNamespace(), state=Path('/nonexistent-state'), ps=lambda: {'runs': []}), opts, card=card, preview=True)
        assert placed['host'] == 'other', placed
        row['refusal'] = 'stale readiness'
        row.pop('disk_free_gb')
        refused = s.admit(SimpleNamespace(runner=SimpleNamespace(), state=Path('/nonexistent-state'), ps=lambda: {'runs': []}), opts, card=card, preview=True)
        assert row['refusal'] == 'stale readiness', row
        assert refused['host'] is None and refused['reason'] == 'no_ready_host: local host is orchestration-only; refused: other: stale readiness', refused
    # A local host that is not orchestration-only still reports the disk measurement failure.
    with patch.object(o, 'placement_policy', return_value=('primary',False)), patch('shutil.disk_usage', side_effect=FileNotFoundError):
        refused = s.admit(SimpleNamespace(runner=SimpleNamespace(), state=Path('/nonexistent-state'), ps=lambda: {'runs': []}), opts, card=card, preview=True)
        assert refused['host'] == 'primary' and refused['reason'].startswith('disk_low: measurement or configuration unavailable'), refused
"#;
