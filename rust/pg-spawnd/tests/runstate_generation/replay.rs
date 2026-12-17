//! Replay the paired B16 captures through installed CLI and MCP entry points.
use super::{install_owner_ssh, install_release, publish, test_python};
use crate::installed_mcp::Shim;
use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// Use the extracted bundle supplied by the operator, preserving only replay metadata.
#[test]
#[ignore = "requires the 12 paired B16 captures in PLANGRAPH_B16_BUNDLE"]
fn owner_state_replay() {
    let bundle =
        PathBuf::from(std::env::var_os("PLANGRAPH_B16_BUNDLE").expect("set PLANGRAPH_B16_BUNDLE"));
    let inventory = fs::read_to_string(bundle.join("runs.tsv")).unwrap();
    let dispatcher_captures = bundle.join("dispatcher");
    let owner_captures = bundle.join("owner/runs");
    let entries: Vec<_> = inventory
        .lines()
        .skip(1)
        .filter_map(|line| {
            line.split('\t')
                .find(|value| pg_worker_core::run::record::valid_run_id(value))
        })
        .filter(|id| {
            dispatcher_captures.join(id).join("record.json").is_file()
                || owner_captures.join(id).join("record.json").is_file()
        })
        .collect();
    assert_eq!(entries.len(), 12, "B16 paired inventory size");
    let root = crate::common::TempDir::new();
    let bin = install_release(root.path());
    let owner = root.path().join("owner");
    let state = root.path().join("dispatcher");
    let mut expected = Vec::new();
    let mut captured_ids = HashSet::new();
    let mut failures = 0;
    for (index, captured) in entries.into_iter().enumerate() {
        assert!(
            captured_ids.insert(captured),
            "duplicate B16 inventory entry"
        );
        let read = |path: PathBuf| -> Value {
            serde_json::from_slice(&fs::read(path).expect("B16 pair record")).unwrap()
        };
        let dispatch = read(dispatcher_captures.join(captured).join("record.json"));
        let origin = read(owner_captures.join(captured).join("record.json"));
        assert!(
            dispatch["run_id"] == captured && origin["run_id"] == captured,
            "B16 pair identity"
        );
        assert!(
            dispatch["card_hash"].is_string() && dispatch["card_hash"] == origin["card_hash"],
            "B16 card identity"
        );
        assert_eq!(dispatch["status"], "running");
        let status = origin["status"].as_str().expect("B16 owner status");
        assert!(matches!(status, "completed" | "failed"));
        failures += usize::from(status == "failed");
        let code = origin["exit_code"].as_i64().expect("B16 owner exit code");
        let start = origin["started"].as_f64().expect("B16 owner start");
        let ended = origin["ended"].as_f64().expect("B16 owner end") - start + 1.0;
        assert!(ended > 1.0, "B16 owner duration");
        let id = format!("run-b16{:02}", index + 1);
        let card = format!("card-b16-{:02}", index + 1);
        publish(
            &state,
            &json!({
                "run_id":id,"card_hash":card,"status":"running","host":"owner-fixture",
                "overflow_remote":true,"role":dispatch["role"],"started":1.0,
            }),
        );
        publish(
            &owner,
            &json!({
                "run_id":id,"card_hash":card,"status":status,"role":origin["role"],
                "started":1.0,"ended":ended,"exit_code":code,
            }),
        );
        expected.push((id, card, status.to_owned(), code, ended));
    }
    assert_eq!(failures, 3);
    let command = setup_transport(root.path(), &bin, &owner, &state);
    let program = bin.join("plangraph-spawn");
    let (_daemon, mut shim) = Shim::start(
        command(&bin.join("pg-spawnd")),
        command(&program),
        &root.path().join("spawnd.sock"),
    );
    // Start through MCP so it has to refresh the original running receipts.
    for (id, card, status, code, ended) in expected {
        let check = |row: &Value| {
            assert_eq!(row["run_id"], id);
            assert_eq!(row["card_hash"], card);
            assert_eq!(row["status"], status);
            assert_eq!(row["exit_code"], code);
            assert_eq!(row["ended"], ended);
        };
        let spawned = shim.run_tool(
            "plangraph_agent_spawn",
            json!({
                "prompt":id, "card":{"run_kind":"native-codex","repo":root.path()},
                "wait_seconds":2,"verbose":true,
            }),
        );
        check(&spawned);
        let observed = shim.run_tool(
            "plangraph_agent_status",
            json!({"run_id":id,"verbose":true}),
        );
        check(&observed);
        for args in [vec!["wait", &id, "--timeout", "2"], vec!["status", &id]] {
            let output = command(&program).args(args).output().unwrap();
            assert_eq!(
                output.status.code().map(i64::from),
                Some(code),
                "{output:?}"
            );
            check(&serde_json::from_slice(&output.stdout).unwrap());
        }
    }
    assert_eq!(
        shim.run_tool("plangraph_agent_ps", json!({}))["runs"],
        json!([])
    );
    let output = command(&program).args(["ps", "--active"]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["runs"],
        json!([])
    );
}

/// Stub launch acknowledgements and SSH, leaving the installed lifecycle transport in use.
fn setup_transport<'a>(
    home: &'a Path,
    bin: &Path,
    owner: &'a Path,
    state: &'a Path,
) -> impl Fn(&Path) -> Command + 'a {
    install_owner_ssh(home, bin);
    let adapter = home.join("adapter");
    write_executable(
        &adapter,
        r#"#!/bin/sh
set -eu
if test "$3" = spawn; then
    for id do :; done
    case "$id" in run-b16[0-9][0-9]) ;; *) exit 2 ;; esac
    cat "$2/runs/$id/record.json"
else
    exec "$PG_SPAWND_PYTHON" -m plangraph.spawner.cli "$@"
fi
"#,
    );
    let python = test_python::command();
    let path = std::env::join_paths([bin, Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    move |program| {
        let mut command = Command::new(program);
        command
            .env_clear()
            .envs(
                python
                    .get_envs()
                    .filter_map(|(key, value)| value.map(|value| (key, value))),
            )
            .env("HOME", home)
            .env("PATH", &path)
            .env("PG_SPAWND_ADAPTER", &adapter)
            .env("PG_SPAWND_PYTHON", python.get_program())
            .env("FIXTURE_OWNER_STATE", owner)
            .env("PLANGRAPH_SPAWN_STATE", state);
        command
    }
}
