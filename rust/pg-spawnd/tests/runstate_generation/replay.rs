//! Replay paired dispatcher and owner records through the installed CLI and MCP.
use super::{install_owner_ssh, install_release, publish, test_python};
use crate::installed_mcp::Shim;
use pg_worker_core::{
    executable_test_support::write_executable,
    run::{record::valid_run_id, review_signal::is_origin_copy},
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, fs, path::Path, process::Command};

struct Pair {
    dispatcher: Value,
    owner: Value,
}

/// Load the repository's sanitized regression inputs as complete record objects.
fn fixture_pairs() -> Vec<Pair> {
    let mut rows = include_str!("../fixtures/runstate/b16.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'));
    assert_eq!(rows.next(), Some("dispatcher_json\towner_json"));
    rows.map(|line| {
        let (dispatcher, owner) = line.split_once('\t').expect("paired fixture records");
        Pair {
            dispatcher: serde_json::from_str(dispatcher).unwrap(),
            owner: serde_json::from_str(owner).unwrap(),
        }
    })
    .collect()
}

/// Join an operator-supplied inventory to both captured records without rewriting them.
fn bundle_pairs(bundle: &Path) -> Vec<Pair> {
    let inventory = fs::read_to_string(bundle.join("runs.tsv")).expect("B16 run inventory");
    inventory
        .lines()
        .skip(1)
        .filter_map(|line| line.split('\t').find(|value| valid_run_id(value)))
        .filter_map(|id| {
            let dispatcher = bundle.join("dispatcher").join(id).join("record.json");
            let owner = bundle.join("owner/runs").join(id).join("record.json");
            (dispatcher.is_file() || owner.is_file()).then(|| {
                let read = |path| serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
                let dispatcher: Value = read(dispatcher);
                let owner: Value = read(owner);
                assert_eq!(
                    dispatcher["run_id"], id,
                    "B16 dispatcher inventory identity"
                );
                assert_eq!(owner["run_id"], id, "B16 owner inventory identity");
                Pair { dispatcher, owner }
            })
        })
        .collect()
}

/// The explicit B16 replay must fail before setup when its bundle is missing.
#[test]
fn owner_state_replay_requires_bundle() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "replay::owner_state_replay",
            "--include-ignored",
            "--nocapture",
        ])
        .env_remove("PLANGRAPH_B16_BUNDLE")
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("set PLANGRAPH_B16_BUNDLE"),
        "{output:?}"
    );
}

/// Replay the supplied B16 captures through the installed CLI and MCP.
#[test]
#[ignore = "requires an extracted B16 bundle in PLANGRAPH_B16_BUNDLE"]
fn owner_state_replay() {
    let bundle = std::env::var_os("PLANGRAPH_B16_BUNDLE")
        .filter(|path| !path.is_empty())
        .expect("set PLANGRAPH_B16_BUNDLE to an extracted B16 bundle directory");
    assert_owner_state_projection(&bundle_pairs(Path::new(&bundle)));
}

/// Exercise installed owner-state projection in CI with repository fixtures.
#[test]
fn owner_state_projection_fixtures() {
    assert_owner_state_projection(&fixture_pairs());
}

/// Install the release and verify the supplied pairs through the public entry points.
fn assert_owner_state_projection(pairs: &[Pair]) {
    assert_eq!(pairs.len(), 12, "B16 paired inventory size");

    let root = crate::common::TempDir::new();
    let bin = install_release(root.path());
    let owner = root.path().join("owner");
    let state = root.path().join("dispatcher");
    let mcp_owner = root.path().join("mcp-owner");
    let mcp_state = root.path().join("mcp-dispatcher");
    let mut ids = BTreeSet::new();
    let mut hosts = BTreeSet::new();
    let mut failures = 0;
    for pair in pairs {
        let id = pair.dispatcher["run_id"]
            .as_str()
            .filter(|id| valid_run_id(id))
            .unwrap();
        assert!(ids.insert(id), "duplicate B16 run ID");
        assert_eq!(pair.owner["run_id"], id, "B16 pair identity");
        assert_eq!(pair.owner["card_hash"], pair.dispatcher["card_hash"]);
        assert!(
            pair.dispatcher["card_hash"].is_string(),
            "B16 card identity"
        );
        assert_eq!(pair.dispatcher["status"], "running");
        assert!(is_origin_copy(&pair.dispatcher), "B16 dispatcher receipt");
        assert!(pair.dispatcher["ended"].is_null());
        assert!(pair.dispatcher["started"].is_number());
        hosts.insert(
            pair.dispatcher["host"]
                .as_str()
                .expect("B16 owner routing label"),
        );
        let status = pair.owner["status"].as_str().expect("B16 owner status");
        assert!(matches!(status, "completed" | "failed"));
        failures += usize::from(status == "failed");
        let start = pair.owner["started"].as_f64().expect("B16 owner start");
        let end = pair.owner["ended"].as_f64().expect("B16 owner end");
        assert!(end > start, "B16 owner duration");
        publish(&state, &pair.dispatcher);
        publish(&mcp_state, &pair.dispatcher);
    }
    assert_eq!(failures, 3);
    fs::create_dir(&owner).unwrap();
    fs::create_dir(&mcp_owner).unwrap();
    install_owner_ssh(root.path(), &bin, hosts);
    let command = setup_transport(root.path(), &bin, &owner, &state);
    let program = bin.join("plangraph-spawn");
    let cli_ps = || {
        let output = command(&program).args(["ps", "--active"]).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_active_pairs(&cli_ps(), &ids);

    for pair in pairs {
        let id = pair.owner["run_id"].as_str().unwrap();
        let code = i32::try_from(
            pair.owner["exit_code"]
                .as_i64()
                .expect("B16 owner exit code"),
        )
        .unwrap();
        let wait_code = match (pair.owner["status"].as_str().unwrap(), code) {
            ("completed", _) => 0,
            ("failed", 0) => 1,
            (_, code) => code,
        };
        publish(&owner, &pair.owner);
        for (args, expected) in [
            (&["wait", id, "--timeout", "2"][..], wait_code),
            (&["status", id][..], code),
        ] {
            let output = command(&program).args(args).output().unwrap();
            assert_eq!(
                output.status.code(),
                Some(i32::from(expected as u8)),
                "{output:?}"
            );
            assert_projected(
                &serde_json::from_slice(&output.stdout).unwrap(),
                &pair.owner,
            );
        }
    }
    assert_eq!(cli_ps()["runs"], json!([]));

    // A fresh journal and dispatcher exercise MCP wait from the original receipts.
    let mcp_command = |path: &Path| {
        let mut child = command(path);
        child
            .env("PLANGRAPH_SPAWN_STATE", &mcp_state)
            .env("FIXTURE_OWNER_STATE", &mcp_owner);
        child
    };
    let (_daemon, mut shim) = Shim::start(
        mcp_command(&bin.join("pg-spawnd")),
        mcp_command(&program),
        &root.path().join("spawnd.sock"),
    );
    let mcp_ps = |shim: &mut Shim| shim.run_tool("plangraph_agent_ps", json!({}));
    assert_active_pairs(&mcp_ps(&mut shim), &ids);
    for pair in pairs {
        let id = pair.owner["run_id"].as_str().unwrap();
        publish(&mcp_owner, &pair.owner);
        let spawned = shim.run_tool(
            "plangraph_agent_spawn",
            json!({
                "prompt":id, "card":{"run_kind":"native-codex","repo":root.path()},
                "wait_seconds":2,"verbose":true,
            }),
        );
        assert_projected(&spawned, &pair.owner);
        let observed = shim.run_tool(
            "plangraph_agent_status",
            json!({"run_id":id,"verbose":true}),
        );
        assert_projected(&observed, &pair.owner);
    }
    assert_eq!(mcp_ps(&mut shim)["runs"], json!([]));
}

/// Ensure the active listing contains each original receipt before owner completion.
fn assert_active_pairs(listing: &Value, ids: &BTreeSet<&str>) {
    let runs = listing["runs"].as_array().unwrap();
    assert_eq!(runs.len(), ids.len());
    assert_eq!(
        runs.iter()
            .map(|run| {
                assert_eq!(run["status"], "unknown");
                run["run_id"].as_str().unwrap()
            })
            .collect::<BTreeSet<_>>(),
        *ids
    );
}

/// Check the installed view against the owner record while retaining the paired card identity.
fn assert_projected(row: &Value, owner: &Value) {
    for key in [
        "run_id",
        "card_hash",
        "status",
        "exit_code",
        "started",
        "ended",
        "reason",
    ] {
        assert_eq!(row[key], owner[key], "{} {key}", owner["run_id"]);
    }
    assert_eq!(row["owner_freshness"], "current");
}

/// Stub launch acknowledgements and SSH, leaving the installed lifecycle transport in use.
fn setup_transport<'a>(
    home: &'a Path,
    bin: &Path,
    owner: &'a Path,
    state: &'a Path,
) -> impl Fn(&Path) -> Command + 'a {
    let adapter = home.join("adapter");
    write_executable(
        &adapter,
        r#"#!/bin/sh
set -eu
test "$1" = --state
if test "$3" = spawn; then
    for id do :; done
    case "$id" in
        run-|*[!a-zA-Z0-9-]*) exit 2 ;;
        run-*) ;;
        *) exit 2 ;;
    esac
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
            .env("PLANGRAPH_SPAWN_STATE", state)
            .current_dir(home);
        command
    }
}
