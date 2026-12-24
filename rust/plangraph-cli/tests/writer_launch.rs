#![cfg(unix)]

use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead as _, BufReader, Write as _},
    net::TcpListener,
    path::Path,
    process::Command,
};

/// The repository entry point feeds the original assignment to the spawner placement owner.
#[test]
fn spawn_writer_preserves_the_writer_card_and_leg() {
    let dir = tempfile::tempdir().unwrap();
    let receiver = dir.path().join("spawner");
    let log = dir.path().join("argv");
    let card = dir.path().join("card.json");
    let prompt = dir.path().join("prompt.txt");
    init_checkout(dir.path());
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
            .env("PLANGRAPH_ENV_FILE", dir.path().join("plangraph.env"))
            .env_remove("PG_URL")
            .env_remove("PG_TOKEN_FILE")
            .current_dir(dir.path())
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

/// The launcher arms the checkout it starts in, so it starts in one.
fn init_checkout(dir: &Path) {
    assert!(pg_worker_core::git_test_support::command(dir)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
}

/// The CLI with the Keeper settings of `dir/plangraph.env` and none of this host.
fn plangraph(dir: &Path) -> Command {
    init_checkout(dir);
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(dir)
        .env("PLANGRAPH_ENV_FILE", dir.join("plangraph.env"))
        .env("no_proxy", "127.0.0.1")
        .env_remove("PG_URL")
        .env_remove("PG_TOKEN_FILE")
        .env_remove("PLANGRAPH_SPAWNER_CMD");
    command
}

/// A Keeper that shows every item as held by a writer lane on another host.
fn held_lane_keeper() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut known = false;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                known |= line
                    .trim()
                    .eq_ignore_ascii_case("authorization: bearer fixture-token");
            }
            let status = if known { "200 OK" } else { "401 Unauthorized" };
            let reply = r#"{"work_exists":{"lanes":["writer-elsewhere"]}}"#;
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
        }
    });
    url
}

/// Stands for the spawner's lane admission, which asks the open lanes of the item with the
/// settings it inherits (`lane_keeper::admit`). Without `PG_URL` it stays local and admits.
const LANE_ASKING_SPAWNER: &str = r#"#!/bin/sh
cd /
if [ -n "$PG_URL" ]; then
  shown=$(curl --silent --fail --header "Authorization: Bearer $(cat "$PG_TOKEN_FILE")" \
    --get --data-urlencode key=demo:BARE --data-urlencode fmt=json "$PG_URL/v1/show") || exit 3
  case $shown in *'"lanes":["'*) echo "lane_collision: $shown" >&2; exit 2;; esac
fi
touch "$FIXTURE_STARTED"
"#;

/// Only the Keeper knows the lane is held elsewhere: with its address and token file in the env
/// file alone, both hand writers refuse the start.
#[test]
fn a_hand_writer_asks_the_keeper_of_the_env_file_about_the_lane() {
    for (verb, extra) in [
        (vec!["spawn-writer"], json!({"item_key":"demo:BARE"})),
        (
            vec!["launch", "writer"],
            json!({"base_ref":"main", "item_keys":["demo:BARE"]}),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        write_executable(at("spawner"), LANE_ASKING_SPAWNER);
        fs::create_dir(at("repo")).unwrap();
        fs::write(at("token"), "fixture-token").unwrap();
        fs::write(at("prompt"), "Plan item: demo:BARE\n").unwrap();
        let settings = format!("PG_URL={}\nPG_TOKEN_FILE=token\n", held_lane_keeper());
        fs::write(at("plangraph.env"), settings).unwrap();
        let mut card = json!({"repo":at("repo"), "run_kind":"native-codex"});
        card.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fs::write(at("card.json"), card.to_string()).unwrap();
        let result = plangraph(dir.path())
            .env("PG_SPAWND_PYTHON", at("spawner"))
            .env("FIXTURE_STARTED", at("started"))
            .args(&verb)
            .arg("--card")
            .arg(at("card.json"))
            .arg("--prompt-file")
            .arg(at("prompt"))
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(2), "{verb:?}: {error}");
        assert!(error.contains("lane_collision"), "{verb:?}: {error}");
        assert!(!at("started").exists(), "{verb:?} started a writer");
    }
}

/// The address of the documented default is configured too once the env file names it: without a
/// token file neither hand writer starts anything.
#[test]
fn a_hand_writer_with_a_keeper_address_and_no_token_file_starts_nothing() {
    for (verb, extra) in [
        (vec!["spawn-writer"], json!({"item_key":"demo:BARE"})),
        (
            vec!["launch", "writer"],
            json!({"base_ref":"main", "item_keys":["demo:BARE"]}),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        write_executable(at("spawner"), "#!/bin/sh\ntouch \"$FIXTURE_STARTED\"\n");
        fs::create_dir(at("repo")).unwrap();
        fs::write(at("prompt"), "Plan item: demo:BARE\n").unwrap();
        fs::write(at("plangraph.env"), "PG_URL=http://127.0.0.1:8765\n").unwrap();
        let mut card = json!({"repo":at("repo"), "run_kind":"native-codex"});
        card.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fs::write(at("card.json"), card.to_string()).unwrap();
        let result = plangraph(dir.path())
            .env("PG_SPAWND_PYTHON", at("spawner"))
            .env("FIXTURE_STARTED", at("started"))
            .args(&verb)
            .arg("--card")
            .arg(at("card.json"))
            .arg("--prompt-file")
            .arg(at("prompt"))
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(2), "{verb:?}: {error}");
        assert!(error.contains("PG_TOKEN_FILE"), "{verb:?}: {error}");
        assert!(!at("started").exists(), "{verb:?} started a writer");
    }
}

/// Without `PG_URL` nothing is handed on: an exported token file path stops at the launcher.
#[test]
fn an_exported_token_file_does_not_reach_the_spawner_without_a_keeper_address() {
    for (verb, extra) in [
        (vec!["spawn-writer"], json!({"item_key":"demo:BARE"})),
        (
            vec!["launch", "writer"],
            json!({"base_ref":"main", "item_keys":["demo:BARE"]}),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        write_executable(
            at("spawner"),
            "#!/bin/sh\nprintf '%s' \"${PG_TOKEN_FILE-unset}\" > \"$FIXTURE_STARTED\"\n",
        );
        fs::create_dir(at("repo")).unwrap();
        fs::write(at("prompt"), "Plan item: demo:BARE\n").unwrap();
        let mut card = json!({"repo":at("repo"), "run_kind":"native-codex"});
        card.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fs::write(at("card.json"), card.to_string()).unwrap();
        let result = plangraph(dir.path())
            .env("PG_TOKEN_FILE", at("token"))
            .env("PG_SPAWND_PYTHON", at("spawner"))
            .env("FIXTURE_STARTED", at("started"))
            .args(&verb)
            .arg("--card")
            .arg(at("card.json"))
            .arg("--prompt-file")
            .arg(at("prompt"))
            .output()
            .unwrap();
        assert!(result.status.success(), "{verb:?}: {result:?}");
        let inherited = fs::read_to_string(at("started")).unwrap();
        assert_eq!(inherited, "unset", "{verb:?}");
    }
}

/// Only a writer launch reads the env file: an unreadable one stops nothing else.
#[test]
fn only_a_writer_launch_needs_a_readable_env_file() {
    let dir = tempfile::tempdir().unwrap();
    // A directory where the file belongs cannot be read.
    fs::create_dir(dir.path().join("plangraph.env")).unwrap();
    for (args, code, expected) in [
        (vec!["launch", "--help"], 0, "usage: plangraph launch"),
        (vec!["launch", "seat"], 2, "--card is required"),
        (vec!["launch", "writer"], 2, "env file unreadable"),
    ] {
        let result = plangraph(dir.path()).args(&args).output().unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(result.status.code(), Some(code), "{args:?}: {said}");
        assert!(said.contains(expected), "{args:?}: {said}");
    }
}
