#[path = "common/spawnd_env.rs"]
mod spawnd_env;
#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// The compatibility review watchdog enforces the wall without edit or CPU samples.
#[test]
fn review_deadline_stops_a_silent_process_without_sampling() {
    let state = tempfile::tempdir().unwrap();
    let output = test_python::command()
        .args([
            "-c",
            r#"
import asyncio
import json
import sys
from types import SimpleNamespace
from unittest.mock import patch
from plangraph.spawner import run_watchdog
from plangraph.spawner.runner import JobInfo, SpawnerRunner

async def run():
    cwd = sys.argv[1]
    job = JobInfo('fixture', 'running', 'review', 'fixture/model', role='review', cwd=cwd)
    job._watchdog_limits = run_watchdog.thresholds({'max_min': .005}, role='review')
    job._watchdog_limits['interval'] = 120
    proc = SimpleNamespace(returncode=None, pid=None, stdin=None,
                           stdout=asyncio.StreamReader(), stderr=asyncio.StreamReader())
    runner = SpawnerRunner(default_cwd=cwd)
    runner.jobs[job.job_id] = job
    runner._processes[job.job_id] = proc

    async def reap(*_args):
        proc.returncode = 124
        proc.stdout.feed_eof()
        proc.stderr.feed_eof()

    with patch.object(runner, '_reap_process', reap), \
         patch.object(run_watchdog, 'edit_signature') as edit, \
         patch.object(run_watchdog, 'cpu_seconds') as cpu:
        await asyncio.wait_for(run_watchdog.collect(runner, job.job_id, proc), timeout=2)
        return {'status': job.status, 'exit': job.exit_code, 'events': job.events,
                'edit_calls': edit.call_count, 'cpu_calls': cpu.call_count,
                'steer_attempts': job.steer_messages}

print(json.dumps(asyncio.run(run())))
"#,
        ])
        .arg(state.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["status"], "timeout");
    assert_eq!(result["exit"], 124);
    assert_eq!(result["edit_calls"], 0);
    assert_eq!(result["cpu_calls"], 0);
    let events = result["events"].as_array().unwrap();
    assert!(events.iter().any(|event| event["rule"] == "max"));
    assert!(events.iter().all(|event| {
        event["event"] != "review_finalize_requested" || event["delivered"] == false
    }));
    assert!(result["steer_attempts"].as_array().unwrap().len() <= 1);
}

fn command(state: &Path) -> Command {
    let mut cmd = Command::new(spawnd_env::spawnd_binary());
    cmd.env("PLANGRAPH_SPAWN_STATE", state);
    cmd
}

fn publish(state: &Path, status: &str, ended: Value) {
    publish_record(
        state,
        &json!({"run_id":"run-fixture","host":"fixture","role":"review",
        "status":status,"started":1,"ended":ended,"exit_code":null,
        "stderr_tail":"private output"}),
    );
}

fn publish_record(state: &Path, record: &Value) {
    let mut child = command(state)
        .arg("record-publish")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "{record}").unwrap();
    assert!(child.wait().unwrap().success());
}

fn page(state: &Path, cursor: &str) -> Value {
    let output = command(state)
        .args(["runs", "--changed-since", cursor])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn batch_fix_cross_process_cancellation_remains_terminal_after_the_runner_saves() {
    let state = tempfile::tempdir().unwrap();
    let running = json!({"run_id":"run-fixture","role":"review","status":"running","started":1});
    publish_record(state.path(), &running);
    let mut cancelled = running.clone();
    cancelled["status"] = json!("cancelled");
    cancelled["exit_code"] = json!(1);
    cancelled["ended"] = json!(2);
    publish_record(state.path(), &cancelled);
    let mut late = running;
    late["status"] = json!("failed");
    late["exit_code"] = json!(137);
    late["ended"] = json!(3);
    publish_record(state.path(), &late);
    let record: Value = serde_json::from_slice(
        &std::fs::read(state.path().join("runs/run-fixture/record.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(record, cancelled);
    let rows = page(state.path(), "0");
    assert_eq!(rows["rows"].as_array().unwrap().len(), 2);
    assert_eq!(rows["rows"][1]["status"], "cancelled");
}

#[test]
fn batch_fix_cancel_finishes_when_the_review_ownership_probe_is_unavailable() {
    let state = tempfile::tempdir().unwrap();
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "pg-spawnd"));
    let output = python
        .args([
            "-c",
            r#"
import asyncio, shutil, subprocess, sys
from unittest.mock import patch
from plangraph.spawner.service import SpawnService

async def run():
    service = SpawnService(state=sys.argv[1])
    real_run = subprocess.run
    binary = shutil.which('pg-spawnd')
    for run_id, failure in [('run-missing', RuntimeError('missing binary')),
                            ('run-timedout', subprocess.TimeoutExpired('fixture', 30))]:
        record = dict(run_id=run_id, role='review', status='running', review_checkout=True)
        service._save(record)
        task = asyncio.create_task(asyncio.Event().wait())
        service.tasks[run_id] = task
        def check_owner(argv, **kwargs):
            if 'review-cleanup-owner' in argv:
                raise failure
            return real_run(argv, **kwargs)
        with patch('plangraph.fleet_snapshot._projection_binary', side_effect=(
                failure if run_id == 'run-missing' else None), return_value=binary), \
             patch('subprocess.run', side_effect=check_owner):
            cancelled = await service.cancel(run_id)
        assert task.cancelled()
        assert service.result(run_id) == cancelled
        assert (cancelled['status'], cancelled['exit_code']) == ('cancelled', 1)

asyncio.run(run())
"#,
        ])
        .arg(state.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn batch_fix_legacy_cancellation_survives_a_late_runner_write() {
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("runs/run-legacycancel/record.json");
    for (status, exit, ended) in [
        ("running", Value::Null, Value::Null),
        ("cancelled", json!(1), json!(2)),
        ("failed", json!(137), json!(3)),
    ] {
        let record = json!({
            "run_id":"run-legacycancel","status":status,"exit_code":exit,"ended":ended,
        });
        let mut python = test_python::command();
        assert!(test_python::use_cargo_binary(&mut python, "pg-spawnd"));
        let output = python
            .env_remove("PLANGRAPH_LIFECYCLE_PUBLISHER")
            .args(["-c", "import sys; from pathlib import Path; from plangraph.spawner.remote_ps import publish_run_record; publish_run_record(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3])"])
            .arg(state.path())
            .arg(&path)
            .arg(record.to_string())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let record: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(record["status"], "cancelled");
    assert_eq!(record["exit_code"], 1);
    assert!(!state.path().join("run-lifecycle").exists());
}

#[test]
fn follow_run_child_refuses_cycles_and_returns_the_leaf() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path();
    for (run, child) in [
        ("run-first", "run-second"),
        ("run-second", "run-first"),
        ("run-self", "run-self"),
    ] {
        publish_record(
            state,
            &json!({
                "run_id":run,"status":"completed","child_run_id":child,
            }),
        );
    }
    for run in ["run-first", "run-self"] {
        let output = command(state)
            .args(["runs", "--follow-child", run])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("cyclic writer continuation"));
    }
    publish_record(state, &json!({"run_id":"run-second","status":"running"}));
    let output = command(state)
        .args(["runs", "--follow-child", "run-first"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "run-second");
}

#[test]
fn fix_bhxe_legacy_cancellation_uses_projection_binary_without_path() {
    let temp = tempfile::tempdir().unwrap();
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "pg-spawnd"));
    let output = python
        .env_remove("PLANGRAPH_LIFECYCLE_PUBLISHER")
        .args([
            "-c",
            r#"
import json, os, shutil, sys
from pathlib import Path
from unittest.mock import patch
from plangraph.spawner.remote_ps import publish_run_record

root = Path(sys.argv[1]); state = root / 'state'
binary = shutil.which('pg-spawnd')
name = Path(binary).name
home = root / 'home'
installed = home / '.local' / 'bin' / name
installed.parent.mkdir(parents=True)
shutil.copy2(binary, installed)
os.environ.update(HOME=str(home), USERPROFILE=str(home), PATH=str(root / 'missing'))
path = state / 'runs' / 'run-offpath' / 'record.json'
for status, code in [('running', None), ('cancelled', 1), ('failed', 7)]:
    publish_run_record(state, path, json.dumps(dict(run_id='run-offpath', status=status,
        ended=None if code is None else 2, exit_code=code)))
saved = json.loads(path.read_text())
assert (saved['status'], saved['exit_code']) == ('cancelled', 1), saved
assert (path.parent / 'cancelled').is_file()
assert not (state / 'run-lifecycle').exists()
missing = state / 'runs' / 'run-missing' / 'record.json'
with patch('plangraph.fleet_snapshot._projection_binary', side_effect=RuntimeError('no binary')):
    publish_run_record(state, missing, json.dumps(dict(run_id='run-missing', status='cancelled',
        ended=2, exit_code=1)))
assert json.loads(missing.read_text())['status'] == 'cancelled'
"#,
        ])
        .arg(temp.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn fix_bhxe_spawn_service_wait_reaches_the_leaf_and_refuses_cycles() {
    let temp = tempfile::tempdir().unwrap();
    let mut python = test_python::command();
    assert!(test_python::use_cargo_binary(&mut python, "pg-spawnd"));
    let output = python
        .env_remove("PLANGRAPH_LIFECYCLE_PUBLISHER")
        .args([
            "-c",
            r#"
import asyncio, subprocess, sys
from plangraph.spawner.service import SpawnService

async def main():
    service = SpawnService(state=sys.argv[1])
    def save(id, child=None):
        service._save(dict(run_id=id, child_run_id=child, role='implement',
            status='completed', started=1, ended=2, exit_code=0))
    save('run-root', 'run-middle')
    save('run-middle', 'run-leaf')
    save('run-leaf')
    assert (await asyncio.wait_for(service.wait('run-root'), 5))['run_id'] == 'run-leaf'
    save('run-leaf', 'run-root')
    try:
        await asyncio.wait_for(service.wait('run-root'), 5)
    except subprocess.CalledProcessError as failure:
        assert 'cyclic writer continuation' in failure.stderr, failure.stderr
    else:
        raise AssertionError('wait accepted a cyclic continuation')

asyncio.run(main())
"#,
        ])
        .arg(temp.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn lifecycle_replays_terminal_publication_after_interruption() {
    let state = tempfile::tempdir().unwrap();
    publish(state.path(), "queued", Value::Null);
    let first = page(state.path(), "0");
    assert_eq!(first["rows"][0]["phase"], "queued");

    publish(state.path(), "running", Value::Null);
    let record = state.path().join("runs/run-fixture/record.json");
    let running = std::fs::read(&record).unwrap();
    publish(state.path(), "failed", json!(2));
    publish(state.path(), "failed", json!(2));

    // The event committed, but the process stopped before updating the projection.
    std::fs::write(&record, running).unwrap();
    std::fs::write(state.path().join("run-lifecycle/published"), b"2").unwrap();
    assert!(command(state.path())
        .arg("record-recover")
        .status()
        .unwrap()
        .success());
    let saved: Value = serde_json::from_slice(&std::fs::read(record).unwrap()).unwrap();
    assert_eq!(saved["status"], "failed");
    let resumed = page(state.path(), "1");
    let rows = resumed["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["phase"], "started");
    assert_eq!(rows[1]["phase"], "ended");
    assert_eq!(rows[1]["status"], "failed");
    assert!(rows[1].get("stderr_tail").is_none());
    assert_eq!(resumed["next_cursor"], 3);
}

#[cfg(unix)]
#[test]
fn fleet_review_alert_requires_activity_and_complete_keeper_history() {
    let remote = tempfile::tempdir().unwrap();
    publish_record(
        remote.path(),
        &json!({"run_id":"run-active", "role":"review", "status":"running",
        "pid":123, "started":7000, "stdout_tail":"private prompt output"}),
    );
    let remote_page = page(remote.path(), "0");
    assert_eq!(remote_page["review_projection"], 1);
    assert_eq!(remote_page["rows"][0]["review_activity"], true);
    assert!(remote_page["rows"][0].get("stdout_tail").is_none());
    let local = json!({"rows":[], "next_cursor":0, "more":false, "review_projection":1});

    for mode in [
        "no_acceptance",
        "keeper_acceptance",
        "host_unknown",
        "keeper_unknown",
    ] {
        let state = tempfile::tempdir().unwrap();
        let remote_data = if mode == "host_unknown" {
            json!({"error":"fixture unavailable"})
        } else {
            remote_page.clone()
        };
        let lifecycle = json!({"local":local, "hosts":{"fixture":remote_data},
            "next_cursor":{"local":0, "hosts":{"fixture":remote_data["next_cursor"].as_u64().unwrap_or(0)}}});
        let acceptances = if mode == "keeper_acceptance" {
            json!([{"head":"a".repeat(40), "accepted_at":6000, "seat_runs":["run-seat"]}])
        } else {
            json!([])
        };
        let history = json!({"keeper_seats":[], "head_acceptances":acceptances,
            "complete":mode != "keeper_unknown"});
        let adapter = state.path().join("adapter");
        pg_worker_core::executable_test_support::write_private_executable(&adapter, format!("#!/bin/sh\ncase \"$3\" in\n  runs) printf '%s\\n' '{lifecycle}';;\n  review-receipts) printf '%s\\n' '{history}';;\n  *) exit 2;;\nesac\n"));
        let output = command(state.path())
            .env("PG_SPAWND_ADAPTER", adapter)
            .args([
                "health",
                "report",
                "--fleet",
                "--json",
                "--since",
                "1970-01-01T00:00:00Z",
                "--until",
                "1970-01-01T03:03:20Z",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let review = &report["review_acceptance"];
        assert_eq!(
            review["coverage"]["complete"],
            !mode.ends_with("unknown"),
            "{mode}: {review}"
        );
        assert_eq!(
            review["alerts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|alert| alert["kind"] == "no_head_accepted"),
            mode == "no_acceptance",
            "{mode}: {review}"
        );
        let digest = report["review_acceptance_digest"].as_array().unwrap();
        assert_eq!(
            digest
                .iter()
                .any(|line| line.as_str().unwrap().contains("coverage incomplete")),
            mode.ends_with("unknown"),
            "{mode}: {report}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn external_recovery_removes_a_stale_terminal_marker() {
    let state = tempfile::tempdir().unwrap();
    publish(state.path(), "completed", json!(2));
    let markers = state.path().join("run-lifecycle/external");
    std::fs::create_dir(&markers).unwrap();
    let marker = markers.join("run-fixture");
    std::fs::write(&marker, b"").unwrap();

    assert!(command(state.path())
        .arg("record-recover")
        .status()
        .unwrap()
        .success());
    assert!(!marker.exists(), "terminal marker should be retired");
    assert_eq!(page(state.path(), "0")["next_cursor"], 1);
}

#[cfg(target_os = "linux")]
#[test]
fn external_recovery_reports_record_read_failures_and_keeps_processing() {
    let state = tempfile::tempdir().unwrap();
    publish(state.path(), "completed", json!(2));
    let markers = state.path().join("run-lifecycle/external");
    std::fs::create_dir(&markers).unwrap();
    let unavailable = ["run-missing", "run-unreadable", "run-malformed"];
    for id in unavailable.into_iter().chain(["run-fixture"]) {
        std::fs::write(markers.join(id), b"").unwrap();
    }
    std::fs::create_dir_all(state.path().join("runs/run-unreadable/record.json")).unwrap();
    let malformed = state.path().join("runs/run-malformed/record.json");
    std::fs::create_dir(malformed.parent().unwrap()).unwrap();
    std::fs::write(malformed, b"{").unwrap();

    let output = command(state.path())
        .arg("record-recover")
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    for id in unavailable {
        assert!(stderr.contains(id), "missing diagnostic for {id}: {stderr}");
        assert!(markers.join(id).exists(), "{id} should remain retryable");
    }
    assert!(!markers.join("run-fixture").exists());
}

#[test]
fn legacy_spawner_publishes_and_replays_backlog_after_host_recovers() {
    if !cfg!(unix) {
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bin = spawnd_env::spawnd_binary();
    let path = std::env::join_paths(std::iter::once(bin.parent().unwrap().to_owned()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    let output = test_python::command()
        .env("PYTHONPATH", repo.join("src"))
        .env("PATH", path)
        .arg("-c")
        .arg(
            r#"
import json, os, sys
from pathlib import Path
from subprocess import CalledProcessError
from unittest.mock import patch
from plangraph.spawner.remote_ps import changed_runs
from plangraph.spawner.service import SpawnService

state, binary = sys.argv[1:]
publisher = 'PLANGRAPH_LIFECYCLE_PUBLISHER'
with patch.dict(os.environ):
    os.environ.pop(publisher, None)
    with patch('plangraph.fleet_snapshot._projection_binary', side_effect=AssertionError('unexpected publisher lookup')):
        compat = str(Path(state) / 'compat')
        service = SpawnService(state=compat)
        record = {'run_id':'run-compat','status':'running','started':1,'role':'review'}
        service._save(record)
        assert service.result('run-compat')['status'] == 'running'
        assert not (Path(compat) / 'run-lifecycle').exists()
    os.environ[publisher] = binary
    service = SpawnService(state=state)
    run = {'run_id':'run-legacy','status':'running','started':1,'role':'review'}
    service._save(run)
    service._save(dict(run, status='failed', ended=2, exit_code=7))
    with patch('plangraph.spawner.remote_ps.lifecycle_command', side_effect=CalledProcessError(2, 'record-publish')):
        try:
            service._save(dict(run, status='completed', ended=3, exit_code=0))
        except CalledProcessError:
            pass
        else:
            raise AssertionError('publisher failure was swallowed')
        assert service.result('run-legacy')['status'] == 'failed'

    def offline(host, timeout):
        assert host['lifecycle_cursor'] == 0
        raise TimeoutError()
    def online(host, timeout):
        assert host['lifecycle_cursor'] == 0
        return json.dumps({'rows':[{'seq':1,'phase':'ended','status':'failed'}],
                           'next_cursor':1,'more':False})
    with patch('plangraph.spawner.remote_ps.configured_hosts', return_value=[{'name':'fixture'}]):
        first = changed_runs(state, {}, transport=offline)
        assert [r['phase'] for r in first['local']['rows']] == ['started','ended']
        assert first['hosts']['fixture']['error']
        second = changed_runs(state, first['next_cursor'], transport=online)
        assert second['local']['rows'] == []
        assert second['hosts']['fixture']['rows'][0]['status'] == 'failed'
        assert second['next_cursor']['hosts']['fixture'] == 1
        from plangraph.spawner.stall_probe import probe_run
        orphan = {'run_id':'run-orphan','status':'running','started':1,'role':'review','pid':123}
        service._save(orphan)
        with patch('plangraph.spawner.stall_probe.os.kill', side_effect=ProcessLookupError()):
            assert probe_run(state, orphan, 3)['rule'] == 'run-orphan'
        third = changed_runs(state, second['next_cursor'], transport=lambda *_: '{"rows":[],"next_cursor":1,"more":false}')
        assert [r['status'] for r in third['local']['rows']] == ['running','failed']

"#,
        )
        .arg(state.path())
        .arg(bin)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
