#![cfg(unix)]

use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{
    fs,
    process::Command,
    sync::{Arc, Mutex},
};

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

#[path = "spec_gate_support/mod.rs"]
mod spec_gate_support;

/// The hand entries ask the gate before the spawner runs and hand it only the started members.
#[test]
fn hand_and_external_entry_go_through_writer_admission() {
    let repo = spec_gate_support::Repo::new();
    repo.spec("READY", &["src/ready.rs"]);
    repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let reserved = Arc::new(Mutex::new(Vec::new()));
    let seen = reserved.clone();
    let url = spec_gate_support::keeper(move |body: Value| {
        Ok(match body["op"].as_str().unwrap() {
            "check" => {
                let rows: Vec<Value> = body["keys"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|key| {
                        let code = key
                            .as_str()
                            .unwrap()
                            .ends_with("HELD")
                            .then_some("needs_spec");
                        let detail = if code.is_some() {
                            "not on main"
                        } else {
                            "receipt 0123abc"
                        };
                        json!({"key":key,"mode":"enforce","code":code,"detail":detail})
                    })
                    .collect();
                json!({ "items": rows })
            }
            "reserve" => {
                seen.lock().unwrap().push(body["keys"].clone());
                json!({"run":"run-1","owned":[],"joined":{}})
            }
            _ => json!({}),
        })
    });

    let dir = tempfile::tempdir().unwrap();
    let receiver = dir.path().join("spawner");
    let log = dir.path().join("argv");
    let card = dir.path().join("card.json");
    let prompt = dir.path().join("prompt.txt");
    let token = dir.path().join("token");
    fs::write(&token, "fixture-token\n").unwrap();
    write_executable(
        &receiver,
        "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in @*) cat \"${a#@}\" > \"$FIXTURE_ARGV.card\";; */prompt.txt) cat \"$a\" > \"$FIXTURE_ARGV.prompt\";; esac; done\n",
    );
    let launch = |entry: &[&str]| {
        let _ = fs::remove_file(dir.path().join("argv.card"));
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env("PG_SPAWND_PYTHON", &receiver)
            .env("FIXTURE_ARGV", &log)
            .env("PG_URL", &url)
            .env("PG_TOKEN_FILE", &token)
            .args(entry)
            .arg("--card")
            .arg(&card)
            .arg("--prompt-file")
            .arg(&prompt)
            .output()
            .unwrap()
    };
    let roster = |owner_named: bool| {
        json!({"run_kind":"agy","repo":repo.path(),"owner_named":owner_named,
            "item_key":"plangraph:READY","item_keys":["plangraph:READY","plangraph:HELD"]})
    };
    let brief = format!(
        "PLANGRAPH-BATCH-INPUT-V1\n{}",
        json!({"items":[{"key":"plangraph:READY"},{"key":"plangraph:HELD"}],
            "run":{"trailers":["Plan-Item: plangraph:READY","Plan-Item: plangraph:HELD"]}})
    );
    fs::write(&card, roster(true).to_string()).unwrap();
    fs::write(&prompt, &brief).unwrap();
    let result = launch(&["spawn-writer"]);
    assert!(result.status.success(), "{result:?}");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("returned to the pool: plangraph:HELD: needs_spec"));
    assert!(stderr.contains("started: plangraph:READY"));
    let started: Value =
        serde_json::from_slice(&fs::read(dir.path().join("argv.card")).unwrap()).unwrap();
    assert_eq!(started["item_keys"], json!(["plangraph:READY"]));
    let narrowed = fs::read_to_string(dir.path().join("argv.prompt")).unwrap();
    assert!(!narrowed.contains("plangraph:HELD"), "{narrowed}");
    assert!(narrowed.contains("plangraph spec repair --ref 0123abc plangraph:READY"));
    assert_eq!(fs::read_to_string(&prompt).unwrap(), brief);
    assert_eq!(*reserved.lock().unwrap(), [json!(["plangraph:HELD"])]);

    // Below the floor without the owner, and a plain brief of one waiting item, start nothing.
    for (content, text) in [
        (roster(false), brief.clone()),
        (
            json!({"run_kind":"agy","repo":repo.path()}),
            "Plan item: plangraph:HELD\n".into(),
        ),
    ] {
        fs::write(&card, content.to_string()).unwrap();
        fs::write(&prompt, text).unwrap();
        for entry in [&["spawn-writer"][..], &["launch", "writer"]] {
            // `launch` takes its roster from item_keys.
            if entry[0] == "launch" && content["item_keys"].is_null() {
                continue;
            }
            let result = launch(entry);
            assert!(!result.status.success(), "{result:?}");
            assert!(String::from_utf8_lossy(&result.stderr)
                .contains("spec gate: no member of this launch starts"));
            assert!(!dir.path().join("argv.card").exists());
        }
    }
}
