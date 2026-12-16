//! CLI and compatibility caller contracts for supervisor reconciliation.
#![cfg(target_os = "linux")]

#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

/// Run the actual reconciliation CLI against isolated local state.
fn reconcile(state: &Path, args: &[&str], input: Option<&Value>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .arg("reconcile-supervisors")
        .args(args)
        .env("PLANGRAPH_SPAWN_STATE", state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(input) = input {
        write!(child.stdin.take().unwrap(), "{input}").unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    output
}

/// Write an active run snapshot directly so reconciliation is the only publisher in the test.
fn write_record(state: &Path, id: &str, pid: u32) -> Value {
    let row = json!({"run_id":id, "status":"running", "supervisor_pid":pid, "started":1});
    let dir = state.join("runs").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
    row
}

#[test]
fn reconciliation_cli_returns_a_boolean_terminal_row_or_null() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let mut supervisor = Command::new("true").spawn().unwrap();
    let pid = supervisor.id();
    assert!(supervisor.wait().unwrap().success());
    let dead = write_record(state, "run-dead", pid);
    let live = write_record(state, "run-live", std::process::id());
    for (row, expected) in [
        (&dead, b"true\n".as_slice()),
        (&live, b"false\n".as_slice()),
    ] {
        assert_eq!(reconcile(state, &["--probe"], Some(row)).stdout, expected);
    }
    let settled: Value =
        serde_json::from_slice(&reconcile(state, &["run-dead"], None).stdout).unwrap();
    assert_eq!(settled["run_id"], "run-dead");
    assert_eq!(settled["status"], "failed");
    assert_eq!(settled["reason"], "orphaned");
    assert_eq!(reconcile(state, &["run-live"], None).stdout, b"null\n");

    write_record(state, "run-sweep", pid);
    assert!(reconcile(state, &[], None).stdout.is_empty());
    let row: Value =
        serde_json::from_slice(&std::fs::read(state.join("runs/run-sweep/record.json")).unwrap())
            .unwrap();
    assert_eq!(row["reason"], "orphaned");
}

/// Exercise the Python compatibility entry points when the native helper is unavailable.
fn compatibility_failure(operation: &str) {
    let state = tempfile::tempdir().unwrap();
    let output = test_python::command()
        .args(["-c", r#"
import asyncio, json, subprocess, sys
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from plangraph.spawner import remote_ps, stall_watchdog
from plangraph.spawner.service import SpawnService

state = Path(sys.argv[1])
operation = sys.argv[2]
running = {'run_id': 'run-active', 'status': 'running', 'supervisor_pid': 42}
directory = state / 'runs' / running['run_id']
directory.mkdir(parents=True)
path = directory / 'record.json'
path.write_text(json.dumps(running))
queued = {'status': 'queued', 'queued_until': 1, 'supervisor_stderr_path': str(state / 'seat.log')}
service = SpawnService(state=state)
failures = [FileNotFoundError(), RuntimeError(), subprocess.CalledProcessError(2, 'fixture'),
            subprocess.TimeoutExpired('fixture', 1), SimpleNamespace(stdout=b'bad-json'),
            SimpleNamespace(stdout=b'[]'), SimpleNamespace(stdout=b'{"ok": true}'),
            SimpleNamespace(stdout=b'{"run_id": "run-active", "ended": 2}'),
            SimpleNamespace(stdout=None)]
for failure in failures:
    replacement = ({'side_effect': failure} if isinstance(failure, Exception)
                   else {'return_value': failure})
    with patch.object(remote_ps, 'lifecycle_command', **replacement) as probe:
        if operation == 'wait':
            try:
                asyncio.run(service.wait('run-active', timeout=.05))
            except TimeoutError as error:
                assert 'run wait timed out' in str(error)
            else:
                raise AssertionError('wait did not reach its deadline')
            assert 0 <= probe.call_args.kwargs['timeout'] <= .05
        elif operation == 'inventory':
            assert stall_watchdog.read_runs(state) == [running]
        else:
            assert stall_watchdog._expire_queue(queued, 2) == queued
        probe.assert_called_once()
        assert json.loads(path.read_text()) == running

if operation == 'wait':
    terminal = dict(running, status='failed', ended=1, reason='orphaned')
    with patch.object(remote_ps, 'lifecycle_command',
                      side_effect=[FileNotFoundError(), SimpleNamespace(stdout=json.dumps(terminal))]) as probe:
        assert asyncio.run(service.wait('run-active', timeout=3)) == terminal
        assert probe.call_count == 2
elif operation == 'inventory':
    with patch.object(remote_ps, 'lifecycle_command', side_effect=FileNotFoundError()):
        assert stall_watchdog.sweep_runs(state) == [running]
else:
    with patch.object(remote_ps, 'lifecycle_command', return_value=SimpleNamespace(stdout=b'true')):
        assert stall_watchdog._expire_queue(queued, 2)['reason'] == 'queue_timeout'
"#])
        .arg(state.path())
        .arg(operation)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn wait_reaches_its_deadline_if_reconciliation_is_unavailable() {
    compatibility_failure("wait");
}

#[test]
fn inventory_reads_records_if_reconciliation_is_unavailable() {
    compatibility_failure("inventory");
}

#[test]
fn queue_keeps_its_record_if_the_supervisor_probe_is_unavailable() {
    compatibility_failure("queue");
}
