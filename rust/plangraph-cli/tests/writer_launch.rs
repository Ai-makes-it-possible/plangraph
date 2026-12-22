#![cfg(unix)]
#[path = "../../test_support/spec_gate_keeper.rs"]
mod keeper;

use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{fs, process::Command};

/// The repository entry point feeds the original assignment to the spawner placement owner.
#[test]
fn spawn_writer_preserves_the_writer_card_and_leg() {
    let dir = tempfile::tempdir().unwrap();
    let receiver = dir.path().join("spawner");
    let log = dir.path().join("argv");
    let card = dir.path().join("card.json");
    let prompt = dir.path().join("prompt.txt");
    write_executable(
        &receiver,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$FIXTURE_ARGV\"\nprintf '%s\\n' '{\"run_id\":\"run-fixture\",\"status\":\"running\",\"host\":\"worker\"}'\n",
    );
    fs::write(&prompt, "Plan item: demo:WRITER\n").unwrap();
    for (kind, leg) in [
        ("agy", Some("fixture-agy")),
        ("native-codex", None),
        ("claude", Some("fixture-claude")),
    ] {
        let original = json!({"run_kind":kind, "repo":"/fixture/repo"});
        fs::write(&card, original.to_string()).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .env("PG_SPAWND_PYTHON", &receiver)
            .env("FIXTURE_ARGV", &log)
            .args(["spawn-writer", "--card"])
            .arg(&card)
            .arg("--prompt-file")
            .arg(&prompt)
            .args(["--wait", "2"]);
        if let Some(leg) = leg {
            command.args(["--leg", leg]);
        }
        let result = command.output().unwrap();
        assert!(result.status.success(), "{result:?}");
        let reply: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(reply["run_id"], "run-fixture");
        assert_eq!(reply["host"], "worker");
        let card_arg = format!("@{}", card.display());
        let mut expected = vec![
            "-m",
            "plangraph.spawner.cli",
            "spawn",
            "--role",
            "implement",
            "--card",
            &card_arg,
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--wait",
            "2",
        ];
        if let Some(leg) = leg {
            expected.extend(["--leg", leg]);
        }
        assert_eq!(
            fs::read_to_string(&log)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&card).unwrap()).unwrap(),
            original
        );
        assert_eq!(
            fs::read_to_string(&prompt).unwrap(),
            "Plan item: demo:WRITER\n"
        );
    }
}

/// Both hand launches ask the Keeper's spec gate and start no spawner for a refused writer.
#[test]
fn a_hand_launch_without_a_packet_is_refused_before_the_spawner() {
    let dir = tempfile::tempdir().unwrap();
    let receiver = dir.path().join("spawner");
    let started = dir.path().join("started");
    let card = dir.path().join("card.json");
    let prompt = dir.path().join("prompt.txt");
    let token = dir.path().join("token");
    write_executable(&receiver, "#!/bin/sh\ntouch \"$FIXTURE_STARTED\"\n");
    fs::write(&prompt, "Plan item: demo:BARE\n").unwrap();
    fs::write(&token, "fixture-token").unwrap();
    let head = "0".repeat(40);
    for (verb, original) in [
        (
            vec!["spawn-writer"],
            json!({"repo":dir.path(), "item_key":"demo:BARE"}),
        ),
        (
            vec!["launch", "writer"],
            json!({"repo":dir.path(), "head":head, "item_keys":["demo:BARE"]}),
        ),
    ] {
        let (url, asked) = keeper::refusing_keeper();
        fs::write(&card, original.to_string()).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env("PG_SPAWND_PYTHON", &receiver)
            .env("FIXTURE_STARTED", &started)
            .env("PG_URL", url)
            .env("PG_TOKEN_FILE", &token)
            .args(&verb)
            .arg("--card")
            .arg(&card)
            .arg("--prompt-file")
            .arg(&prompt)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(2), "{verb:?}: {error}");
        assert!(error.contains(keeper::REFUSAL), "{verb:?}: {error}");
        assert!(!started.exists(), "{verb:?} started a spawner");
        let asked: Value = serde_json::from_str(&asked.lock().unwrap()[0]).unwrap();
        assert_eq!(asked, json!({"keys":["demo:BARE"], "path":"hand"}));
    }
}

/// One command prints the gate's counts, and the claim to write a spec goes to the gate.
#[test]
fn spec_starts_and_spec_claim_ask_the_gate() {
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token");
    fs::write(&token, "fixture-token").unwrap();
    for (args, body) in [
        (vec!["spec", "starts"], json!({"report_hours":24})),
        (
            vec!["spec", "starts", "--hours", "6"],
            json!({"report_hours":6}),
        ),
        (
            vec!["spec", "claim", "demo:BARE"],
            json!({"claim_for_spec":"demo:BARE"}),
        ),
    ] {
        let (url, asked) = keeper::refusing_keeper();
        let result = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env("PG_URL", url)
            .env("PG_TOKEN_FILE", &token)
            .args(&args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{args:?}: {result:?}");
        let reply: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(reply["refused"], keeper::REFUSAL);
        let asked: Value = serde_json::from_str(&asked.lock().unwrap()[0]).unwrap();
        assert_eq!(asked, body);
    }
}
