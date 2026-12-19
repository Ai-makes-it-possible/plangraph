use super::{binary, TempDir};
use crate::catalog::test_python;
use serde_json::{json, Value};
use std::process::Command;

/// Probe scopes use the current binding and distinguish a named dual-role probe from a writer sweep.
#[test]
fn probe_scope_resolves_roles_and_refuses_retired_bindings() {
    use std::process::Stdio;
    let hydrogen = json!({"id":"agy-gemini-4-hydrogen-high","model":"gemini-4-hydrogen-high",
        "harness":"agy","roles":["review","implement"]});
    let retired = json!({"id":"other","model":"meta/fixture","harness":"opencode","roles":["review","implement"]});
    let healthy = json!({"id":"healthy-review","model":"opencode-go/fixture","harness":"opencode","roles":["review"]});
    let run = |ids: &[&str], all_writers, reviewers: &[Value]| {
        let input = json!({"registered":[[hydrogen, true],[retired, true]], "reviewers":reviewers,
            "ids":ids,"all_writers":all_writers,"role":null,"dual_role":"agy-gemini-4-hydrogen-high"});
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
    let named = run(&["agy-gemini-4-hydrogen-high"], false, &[]);
    assert!(named.status.success(), "{named:?}");
    let response: Value = serde_json::from_slice(&named.stdout).unwrap();
    assert_eq!(
        response,
        json!({"selected":[0],"review_ids":["agy-gemini-4-hydrogen-high"]})
    );
    let scheduled = run(&[], true, &[retired.clone(), healthy]);
    assert!(scheduled.status.success(), "{scheduled:?}");
    let response: Value = serde_json::from_slice(&scheduled.stdout).unwrap();
    assert_eq!(
        response,
        json!({"selected":[0,3],"review_ids":["healthy-review"]})
    );
    let refused = run(&["other"], false, &[]);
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
