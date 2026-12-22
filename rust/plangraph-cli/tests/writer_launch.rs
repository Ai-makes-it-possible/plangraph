#![cfg(unix)]
#[path = "../../test_support/spec_gate_keeper.rs"]
mod keeper;

use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

/// The CLI with no Keeper settings of the host: only what `dir/plangraph.env` says.
fn plangraph(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .env("PLANGRAPH_ENV_FILE", dir.join("plangraph.env"))
        .env_remove("PG_URL")
        .env_remove("PG_TOKEN_FILE")
        .env_remove("PLANGRAPH_SPAWN_ITEM");
    command
}

/// Name the fake Keeper in the env file alone, as a host's install does.
fn env_file(dir: &Path, url: &str) {
    let token = dir.join("token");
    fs::write(&token, "fixture-token").unwrap();
    let text = format!("PG_URL={url}\nPG_TOKEN_FILE={}\n", token.display());
    fs::write(dir.join("plangraph.env"), text).unwrap();
}

/// The repository entry point feeds the original assignment to the spawner placement owner.
#[test]
fn spawn_writer_preserves_the_writer_card_and_leg() {
    let dir = tempfile::tempdir().unwrap();
    let receiver = dir.path().join("spawner");
    let log = dir.path().join("argv");
    let started_card = dir.path().join("started-card.json");
    let card = dir.path().join("card.json");
    let prompt = dir.path().join("prompt.txt");
    write_executable(
        &receiver,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$FIXTURE_ARGV\"\ncp \"${7#@}\" \"$FIXTURE_CARD\"\nprintf '%s\\n' '{\"run_id\":\"run-fixture\",\"status\":\"running\",\"host\":\"worker\"}'\n",
    );
    fs::write(&prompt, "Plan item: demo:WRITER\n").unwrap();
    for (kind, leg) in [
        ("agy", Some("fixture-agy")),
        ("native-codex", None),
        ("claude", Some("fixture-claude")),
    ] {
        let original = json!({"run_kind":kind, "repo":"/fixture/repo"});
        fs::write(&card, original.to_string()).unwrap();
        let mut command = plangraph(dir.path());
        command
            .env("PG_SPAWND_PYTHON", &receiver)
            .env("FIXTURE_ARGV", &log)
            .env("FIXTURE_CARD", &started_card)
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
        let argv = fs::read_to_string(&log).unwrap();
        // The spawner gets the one copy that was read, not the path again.
        let card_arg = argv.lines().nth(6).unwrap().to_owned();
        assert!(card_arg.starts_with('@'), "{card_arg}");
        assert_ne!(card_arg, format!("@{}", card.display()));
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&started_card).unwrap()).unwrap(),
            original
        );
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
        assert_eq!(argv.lines().collect::<Vec<_>>(), expected);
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

/// A spawner that only leaves a mark, a prompt and the path of a card for one hand launch.
struct Hand {
    dir: tempfile::TempDir,
}

impl Hand {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        write_executable(
            dir.path().join("spawner"),
            "#!/bin/sh\ntouch \"$FIXTURE_STARTED\"\n",
        );
        fs::write(dir.path().join("prompt.txt"), "Plan item: demo:BARE\n").unwrap();
        Self { dir }
    }

    /// Launch `card` with `verb`; `inherited` is the spawner's `PLANGRAPH_SPAWN_ITEM`.
    fn launch(&self, verb: &[&str], card: &Value, inherited: Option<&str>) -> std::process::Output {
        let dir = self.dir.path();
        fs::write(dir.join("card.json"), card.to_string()).unwrap();
        let mut command = plangraph(dir);
        command
            .env("PG_SPAWND_PYTHON", dir.join("spawner"))
            .env("FIXTURE_STARTED", dir.join("started"))
            .args(verb)
            .arg("--card")
            .arg(dir.join("card.json"))
            .arg("--prompt-file")
            .arg(dir.join("prompt.txt"));
        if let Some(key) = inherited {
            command.env("PLANGRAPH_SPAWN_ITEM", key);
        }
        command.output().unwrap()
    }

    fn started(&self) -> bool {
        self.dir.path().join("started").exists()
    }
}

/// Both hand launches ask the Keeper their env file names, with the key the run record takes,
/// and start no spawner for a refused writer.
#[test]
fn a_hand_launch_without_a_packet_is_refused_before_the_spawner() {
    let hand = Hand::new();
    let repo = hand.dir.path();
    let head = "0".repeat(40);
    for (verb, card, inherited) in [
        (
            vec!["spawn-writer"],
            json!({"repo":repo}),
            Some("demo:BARE"),
        ),
        (
            vec!["spawn-writer"],
            json!({"repo":repo, "item_key":"demo:BARE", "item":"demo:UNUSED"}),
            Some("demo:PARENT"),
        ),
        (
            vec!["launch", "writer"],
            json!({"repo":repo, "head":head, "item_keys":["demo:BARE"]}),
            None,
        ),
    ] {
        let (url, asked) = keeper::gate_keeper(true);
        env_file(repo, &url);
        let result = hand.launch(&verb, &card, inherited);
        let error = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(2), "{card}: {error}");
        assert!(error.contains(keeper::REFUSAL), "{card}: {error}");
        assert!(!hand.started(), "{card} started a spawner");
        let asked: Value = serde_json::from_str(&asked.lock().unwrap()[0]).unwrap();
        assert_eq!(asked, json!({"keys":["demo:BARE"], "path":"hand"}));
    }
}

/// A notice and an unanswered question reach the person, and the writer starts.
#[test]
fn a_hand_launch_prints_the_notice_and_the_unknown_answer() {
    let card = json!({"item_key":"demo:BARE"});
    let (url, _asked) = keeper::gate_keeper(false);
    for (url, line) in [
        (url, format!("spec gate notice: {}", keeper::REFUSAL)),
        (
            "http://127.0.0.1:1".to_owned(),
            "spec gate: unknown (keeper unreachable); the start goes on".to_owned(),
        ),
    ] {
        let hand = Hand::new();
        env_file(hand.dir.path(), &url);
        let result = hand.launch(&["spawn-writer"], &card, None);
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success(), "{error}");
        assert!(error.lines().any(|seen| seen == line), "{error}");
        assert!(hand.started());
    }
}

/// One command prints the gate's counts, and the claim to write a spec goes to the gate.
#[test]
fn spec_starts_and_spec_claim_ask_the_gate() {
    let dir = tempfile::tempdir().unwrap();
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
        let (url, asked) = keeper::gate_keeper(true);
        env_file(dir.path(), &url);
        let result = plangraph(dir.path()).args(&args).output().unwrap();
        assert!(result.status.success(), "{args:?}: {result:?}");
        let reply: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(reply["refused"], keeper::REFUSAL);
        let asked: Value = serde_json::from_str(&asked.lock().unwrap()[0]).unwrap();
        assert_eq!(asked, body);
    }
}
