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
    let origin = repo.path().to_str().unwrap();
    repo.git(&["remote", "add", "origin", origin]);
    repo.git(&["fetch", "-q", "origin"]);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let url = spec_gate_support::keeper(move |body: Value| {
        let op = body["op"].as_str().unwrap();
        let mut seen = seen.lock().unwrap();
        seen.push((op.to_owned(), body["keys"].clone()));
        let refreshed = seen.iter().any(|(op, _)| op == "release");
        Ok(match op {
            "check" => {
                let rows: Vec<Value> = body["keys"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|key| {
                        let name = key.as_str().unwrap();
                        // FIXED is admitted only once the refresh has run.
                        let code = (name.ends_with("HELD")
                            || name.ends_with("FIXED") && !refreshed)
                            .then_some("needs_spec");
                        let detail = match code {
                            Some(_) => "not on main",
                            None if name.ends_with("FIXED") => "receipt 0123abc",
                            None => "current",
                        };
                        json!({"key":key,"mode":"enforce","code":code,"detail":detail})
                    })
                    .collect();
                json!({ "items": rows })
            }
            "reserve" => json!({"run":"run-1","owned":[],"joined":{}}),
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
    // A roster card passes the spawner's own batch admission.
    write_executable(
        &receiver,
        "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in @*) cat \"${a#@}\" > \"$FIXTURE_ARGV.card\"; if grep -q item_keys \"${a#@}\"; then \"$FIXTURE_PLANGRAPH\" batch admit < \"${a#@}\" || exit 2; fi;; */prompt.txt) cat \"$a\" > \"$FIXTURE_ARGV.prompt\";; esac; done\n",
    );
    let launch = |entry: &[&str]| {
        let _ = fs::remove_file(dir.path().join("argv.card"));
        asked.lock().unwrap().clear();
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env("PG_SPAWND_PYTHON", &receiver)
            .env("FIXTURE_ARGV", &log)
            .env("FIXTURE_PLANGRAPH", env!("CARGO_BIN_EXE_plangraph"))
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
    let started_card = || -> Value {
        serde_json::from_slice(&fs::read(dir.path().join("argv.card")).unwrap()).unwrap()
    };
    let roster = |owner_named: bool, ids: &[&str]| {
        let keys: Vec<String> = ids.iter().map(|id| format!("plangraph:{id}")).collect();
        json!({"run_kind":"agy","repo":repo.path(),"owner_named":owner_named,
            "item_key":keys[0],"item_keys":keys})
    };
    let typed = |ids: &[&str]| {
        let items: Vec<Value> = ids
            .iter()
            .map(|id| json!({"key":format!("plangraph:{id}"),"brief":"work"}))
            .collect();
        let trailers: Vec<String> = ids
            .iter()
            .map(|id| format!("Plan-Item: plangraph:{id}"))
            .collect();
        format!(
            "PLANGRAPH-BATCH-INPUT-V1\n{}",
            json!({"items":items,"run":{"trailers":trailers}})
        )
    };

    let brief = typed(&["READY", "FIXED", "HELD"]);
    fs::write(&card, roster(true, &["READY", "FIXED", "HELD"]).to_string()).unwrap();
    fs::write(&prompt, &brief).unwrap();
    let result = launch(&["spawn-writer"]);
    assert!(result.status.success(), "{result:?}");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("returned to the pool: plangraph:HELD: needs_spec"));
    assert!(stderr.contains("started: plangraph:READY, plangraph:FIXED"));
    assert_eq!(
        started_card()["item_keys"],
        json!(["plangraph:READY", "plangraph:FIXED"])
    );
    let narrowed = fs::read_to_string(dir.path().join("argv.prompt")).unwrap();
    assert!(!narrowed.contains("plangraph:HELD"), "{narrowed}");
    assert!(narrowed.contains("plangraph spec repair --ref 0123abc plangraph:FIXED"));
    assert_eq!(fs::read_to_string(&prompt).unwrap(), brief);
    let ops: Vec<String> = asked.lock().unwrap().iter().map(|a| a.0.clone()).collect();
    assert_eq!(ops, ["check", "reserve", "release", "check"]);
    assert_eq!(
        asked.lock().unwrap()[1].1,
        json!(["plangraph:FIXED", "plangraph:HELD"])
    );

    // One started member is an ordinary launch; a BOM and CRLF change nothing.
    let mut content = roster(true, &["READY", "HELD"]);
    content["item"] = json!("plangraph:HELD");
    content["batch_reason"] = json!("fix-round: fixture");
    fs::write(&card, format!("\u{feff}{content}")).unwrap();
    let brief = typed(&["READY", "HELD"]).replacen('\n', "\r\n", 1);
    fs::write(&prompt, format!("\u{feff}{brief}")).unwrap();
    let result = launch(&["spawn-writer"]);
    assert!(result.status.success(), "{result:?}");
    let started = started_card();
    assert_eq!(started["item_key"], "plangraph:READY");
    for dropped in ["item", "item_keys", "batch_reason"] {
        assert!(started.get(dropped).is_none(), "{started}");
    }
    let narrowed = fs::read_to_string(dir.path().join("argv.prompt")).unwrap();
    assert!(!narrowed.contains("plangraph:HELD"), "{narrowed}");

    // Below the floor without the owner, and a plain brief of one waiting item, start nothing.
    for (content, text) in [
        (roster(false, &["READY", "HELD"]), typed(&["READY", "HELD"])),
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
