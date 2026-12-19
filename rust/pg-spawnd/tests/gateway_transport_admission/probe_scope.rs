use super::{binary, TempDir};
use crate::catalog::test_python;
use serde_json::{json, Value};
use std::process::Command;

#[test]
fn bundled_reviewer_sweep_reaches_the_scope_aware_adapter() {
    let state = TempDir::new();
    let fixture = state.path().join("fixture-python");
    pg_worker_core::executable_test_support::write_executable(
        &fixture,
        "#!/bin/sh\ntest \"$1:$2:$3:$4\" = '-m:plangraph.spawner.cli:probe:--all-reviewers' || exit 3\nprintf '{\"ok\":true}'\n",
    );
    let output = Command::new(binary::spawnd())
        .args(["probe", "--all-reviewers", "--json"])
        .env_remove("PG_SPAWND_ADAPTER")
        .env("PG_SPAWND_PYTHON", &fixture)
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"ok":true})
    );
}

#[test]
fn checkout_probe_launch_pins_the_checked_executable_and_refuses_model_substitution() {
    use std::{fs, os::unix::fs::symlink, process::Stdio};
    let temp = TempDir::new();
    let cwd = temp.path().canonicalize().unwrap();
    let candidate = cwd.join("client");
    for name in ["approved", "muse"] {
        pg_worker_core::executable_test_support::write_executable(
            cwd.join(name),
            "#!/bin/sh\nexit 0\n",
        );
    }
    symlink("approved", &candidate).unwrap();
    let check = |model: &str, renderer: &str| {
        let mut launch = Command::new(binary::spawnd())
            .arg("checkout-launch")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(launch.stdin.take().unwrap(), &json!({
            "program":"client", "cwd":cwd,"path":".","model":model,"args":["run","--model",renderer]
        })).unwrap();
        let output = launch.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(
        check("opencode-go/a", "opencode-go/a"),
        json!([cwd.join("approved"), null, null])
    );
    for (model, renderer) in [("meta/a", "opencode-go/a"), ("opencode-go/a", "meta/a")] {
        let refused = check(model, renderer);
        assert_eq!(refused[2]["code"], "gateway_transport_disabled");
        assert!(refused[1]
            .as_str()
            .unwrap()
            .contains("direct Meta API transport"));
    }
    fs::remove_file(&candidate).unwrap();
    symlink("muse", &candidate).unwrap();
    let refused = check("opencode-go/a", "opencode-go/a");
    assert_eq!(refused[2]["code"], "gateway_transport_disabled");
    assert!(refused[1].as_str().unwrap().contains("native Muse CLI"));
}

/// A refused renderer target reaches the local fault surface before the checkout creates a child.
#[test]
fn checkout_runner_refuses_a_retired_probe_executable_before_process_creation() {
    use std::os::unix::fs::symlink;
    let temp = TempDir::new();
    let retired = temp.path().join("muse");
    let named = temp.path().join("codex");
    pg_worker_core::executable_test_support::write_executable(&retired, "#!/bin/sh\nexit 1\n");
    symlink(&retired, &named).unwrap();
    let output = test_python::command()
        .env("PLANGRAPH_LIFECYCLE_PUBLISHER", binary::spawnd())
        .env("PLANGRAPH_CODEX_BIN", &named)
        .current_dir(temp.path())
        .args(["-c", r#"
import asyncio
import json
from plangraph.spawner import host_ready, resolver
from plangraph.spawner.runner import SpawnerRunner

host_ready.cargo_child_env = lambda env, **kwargs: env
async def ready(*args, **kwargs):
    return None
resolver.host_skip_reason_async = ready
async def unexpected_launch(*args, **kwargs):
    raise AssertionError('permanently disabled executable reached process_factory')

async def run():
    runner = SpawnerRunner(process_factory=unexpected_launch)
    job = await runner.spawn('Reply OK.', model_or_combo='gpt-6.2-sol-medium', client='codex',
                             role='review', gateway=False, allow_shas=())
    print(json.dumps(dict(status=job.status, reason=job.stderr, fault=job._local_launch_fault.public())))
asyncio.run(run())
"#]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let row: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(row["status"], "failed");
    assert_eq!(row["fault"]["code"], "gateway_transport_disabled");
    assert!(row["reason"].as_str().unwrap().contains("native Muse CLI"));
}

/// Probe scopes use the current binding and distinguish a named dual-role probe from a writer sweep.
#[test]
fn probe_scope_resolves_roles_and_refuses_retired_bindings() {
    use std::process::Stdio;
    let hydrogen = json!({"id":"agy-gemini-4-hydrogen-high","model":"gemini-4-hydrogen-high",
        "harness":"agy","roles":["review","implement"]});
    let retired = json!({"id":"other","model":"meta/fixture","harness":"opencode","roles":["review","implement"]});
    let healthy = json!({"id":"healthy-review","model":"opencode-go/fixture","harness":"opencode","roles":["review"]});
    let run = |ids: &[&str], all_writers, all_reviewers, reviewers: &[Value]| {
        let input = json!({"registered":[[hydrogen, true],[retired, true]], "reviewers":reviewers,
            "ids":ids,"all_writers":all_writers,"all_reviewers":all_reviewers,
            "role":null,"dual_role":"agy-gemini-4-hydrogen-high"});
        let mut child = Command::new(binary::spawnd())
            .arg("probe-scope")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(child.stdin.take().unwrap(), &input).unwrap();
        child.wait_with_output().unwrap()
    };
    let named = run(&["agy-gemini-4-hydrogen-high"], false, false, &[]);
    assert!(named.status.success(), "{named:?}");
    let response: Value = serde_json::from_slice(&named.stdout).unwrap();
    assert_eq!(
        response,
        json!({"selected":[0],"review_ids":["agy-gemini-4-hydrogen-high"],"scheduled":false})
    );
    let mixed = run(&[], true, true, &[retired.clone(), healthy]);
    assert!(mixed.status.success(), "{mixed:?}");
    let response: Value = serde_json::from_slice(&mixed.stdout).unwrap();
    assert_eq!(
        response,
        json!({"selected":[0,3],"review_ids":["healthy-review"],"scheduled":false})
    );
    let scheduled = run(&[], false, true, std::slice::from_ref(&retired));
    assert!(scheduled.status.success(), "{scheduled:?}");
    let response: Value = serde_json::from_slice(&scheduled.stdout).unwrap();
    assert_eq!(
        response,
        json!({"selected":[],"review_ids":[],"scheduled":true})
    );
    let refused = run(&["other"], false, false, &[]);
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("gateway_transport_disabled"));
}

/// The installed writer sweep preserves Hydrogen's writer role in the bundled scheduler.
#[test]
fn installed_bundled_writer_probe_keeps_the_dual_role_writer_prompt() {
    let state = TempDir::new();
    let interpreter = state.path().join("fixture-python");
    pg_worker_core::executable_test_support::write_executable(
        &interpreter,
        "#!/bin/sh\nshift 2\nexec \"$FIXTURE_PYTHON\" -c \"$FIXTURE_PROBE\" \"$@\"\n",
    );
    let python = test_python::command();
    let python_path = python
        .get_envs()
        .find_map(|(key, value)| (key == "PYTHONPATH").then_some(value).flatten())
        .unwrap();
    let output = Command::new(binary::spawnd())
        .arg("--state").arg(state.path()).args(["probe", "--all-writers", "--json"])
        .env_remove("PG_SPAWND_ADAPTER")
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .env("PG_SPAWND_PYTHON", &interpreter)
        .env("FIXTURE_PYTHON", python.get_program())
        .env("PYTHONPATH", python_path)
        .env("FIXTURE_PROBE", r#"
import sys
from types import SimpleNamespace
from plangraph.planner import legs
from plangraph.routing_support.leg_state import LegStateStore
from plangraph.spawner import cli, leg_probe

hydrogen = next(leg for leg in legs.DEFAULT_LEGS if leg.id == legs.REVIEW_HYDROGEN)
retired = next(leg for leg in legs.DEFAULT_LEGS if leg.id == legs.REVIEW_MUSE_META)
legs.DEFAULT_LEGS = (hydrogen, retired)
leg_probe.resolve_harness_client = lambda harness: ('fixture', ())
async def writer_probe(runner, leg, **kwargs):
    assert leg is hydrogen and 'role' not in kwargs
    return dict(ok=True, reason='', seconds=0)
leg_probe.probe = writer_probe
cli.SpawnService = lambda **kwargs: SimpleNamespace(runner=SimpleNamespace(leg_reader=LegStateStore(':memory:')), close=lambda: None)
raise SystemExit(cli.main(sys.argv[1:]))
"#)
        .output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let passed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        passed["probes"],
        json!([{ "id":"agy-gemini-4-hydrogen-high","ok":true,"reason":"","seconds":0 }])
    );
}
