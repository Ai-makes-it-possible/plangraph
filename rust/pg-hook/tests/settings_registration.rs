#![cfg(unix)]
//! The SendMessage guards run through the hook commands the repository's Claude settings register.
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn registered_commands() -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.claude/settings.json");
    let settings: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    settings["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|group| group["matcher"] == "SendMessage")
        .flat_map(|group| group["hooks"].as_array().unwrap())
        .inspect(|hook| {
            assert_eq!(hook["type"], "command");
            assert_eq!(hook["onFailure"], "block");
        })
        .map(|hook| hook["command"].as_str().unwrap().to_owned())
        .collect()
}

/// Exit code of every registered command for one SendMessage payload, in registration order.
fn run_registered(home: &Path, state: &Path, to: &str, message: &str) -> Vec<Option<i32>> {
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "session_id": "s",
        "tool_name": "SendMessage",
        "tool_input": {"to": to, "message": message},
    });
    registered_commands()
        .iter()
        .map(|command| {
            let mut child = Command::new("sh")
                .args(["-c", command])
                .env("HOME", home)
                .env("XDG_STATE_HOME", state)
                .env("ROUTING_STATE_DIR", state.join("routing"))
                .env_remove("ROUTER_INBOX_DIR")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            // A missing binary exits before reading the payload.
            let _ = writeln!(child.stdin.take().unwrap(), "{payload}");
            child.wait().unwrap().code()
        })
        .collect()
}

fn install(home: &Path) {
    let hooks = home.join(".local/share/plangraph/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_pg-hook"), hooks.join("pg-hook")).unwrap();
}

#[test]
fn the_guard_is_registered_on_sendmessage_and_refuses_through_the_registration() {
    let home = tempfile::tempdir().unwrap();
    install(home.path());
    let state = tempfile::tempdir().unwrap();
    let inbox = state.path().join("routing/inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    let key = inbox.join("L0.md");
    std::fs::write(&key, "").unwrap();
    std::fs::write(
        inbox.join("offsets.json"),
        json!({key.to_str().unwrap(): 0}).to_string(),
    )
    .unwrap();
    // One command decides the time check and the filing on a single clock reading.
    assert_eq!(registered_commands().len(), 1);
    assert!(registered_commands()[0].contains("message-route"));
    assert_eq!(
        run_registered(
            home.path(),
            state.path(),
            "peer",
            "Created at 2099-01-01T04:02:00Z"
        ),
        [Some(2)]
    );
    assert_eq!(
        run_registered(home.path(), state.path(), "routing", "DONE train 29"),
        [Some(2)]
    );
    assert_eq!(
        run_registered(home.path(), state.path(), "routing", "BLOCKED review"),
        [Some(0)]
    );
    // A routine line with a placeholder time is refused and never filed.
    let filed = std::fs::read_to_string(&key).unwrap();
    assert_eq!(filed.lines().count(), 1, "{filed}");
    assert_eq!(
        run_registered(home.path(), state.path(), "routing", "DONE at 05:4xZ"),
        [Some(2)]
    );
    assert_eq!(std::fs::read_to_string(&key).unwrap(), filed);
    let rows = std::fs::read_to_string(inbox.join("diversions.jsonl")).unwrap();
    assert_eq!(rows.lines().count(), 1, "{rows}");
}

#[test]
fn a_host_without_the_installed_binary_sends_the_message() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    assert_eq!(
        run_registered(home.path(), state.path(), "routing", "DONE x"),
        [Some(1)]
    );
}

#[test]
fn the_registered_credential_guard_blocks_a_fixture_read() {
    let home = tempfile::tempdir().unwrap();
    install(home.path());
    let hook = credential_read_hook();
    assert_eq!(hook["onFailure"], "block");
    let mut child = Command::new("sh")
        .args(["-c", hook["command"].as_str().unwrap()])
        .env("HOME", home.path())
        .env_remove("XDG_CONFIG_HOME")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        &mut child.stdin.take().unwrap(),
        "{}",
        json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Read",
            "tool_input": {"file_path": "~/.config/plangraph/fixture.key"},
        })
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("fixture.key"));
}

/// Read the registered credential guard, including its configured failure behavior.
fn credential_read_hook() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.claude/settings.json");
    let settings: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let hook = &settings["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["matcher"] == "Bash|Read|Grep")
        .expect("credential read matcher")["hooks"][0];
    hook.clone()
}

#[test]
fn missing_credential_guard_blocks_with_one_recovery_instruction() {
    let home = tempfile::tempdir().unwrap();
    let hook = credential_read_hook();
    assert_eq!(hook["onFailure"], "block");
    let output = Command::new("sh")
        .args(["-c", hook["command"].as_str().unwrap()])
        .env("HOME", home.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(error.lines().count(), 1, "{error:?}");
    assert!(error.contains(
        &home
            .path()
            .join(".local/share/plangraph/hooks/pg-hook")
            .display()
            .to_string()
    ));
    assert!(error.contains("tools/hooks/install_hooks.sh"));
}

/// An implementer prompt must cite a persisted no-leg refusal from the implement route.
#[test]
fn agent_writer_route_registration_checks_the_attached_route_run() {
    let home = tempfile::tempdir().unwrap();
    install(home.path());
    let state = tempfile::tempdir().unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.claude/settings.json");
    let settings: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let hook = settings["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["matcher"] == "Agent")
        .expect("Agent route guard")["hooks"][0]
        .clone();
    assert_eq!(hook["onFailure"], "block");
    let run = |prompt: &str| {
        let mut child = Command::new("sh")
            .args(["-c", hook["command"].as_str().unwrap()])
            .env("HOME", home.path())
            .env("PLANGRAPH_SPAWN_STATE", state.path())
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(
            &mut child.stdin.take().unwrap(),
            "{}",
            json!({
                "hook_event_name": "PreToolUse", "tool_name": "Agent",
                "tool_input": {"prompt":prompt}
            })
        )
        .unwrap();
        child.wait_with_output().unwrap()
    };

    let prompt = "Role: implementer\n\nImplement this fixture.";
    let refused = run(prompt);
    let headers: Value = serde_json::from_str(pg_worker_core::writer_prompt::ROLE_HEADERS).unwrap();
    let implementer = headers["roles"]["implement"]
        .as_str()
        .unwrap()
        .replace("{agent}", "the fixture agent");
    for prefaced in [
        format!("# Work brief\n\n{prompt}"),
        "# Work brief\n\n---\nname: batch-writer\n---\n".into(),
        format!("# Work brief\n\n{implementer}"),
    ] {
        assert_eq!(run(&prefaced).status.code(), Some(2), "{prefaced}");
    }
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Route-Run"));
    assert!(run("Role: reviewer\n\nReview this fixture.")
        .status
        .success());

    let id = format!("run-{}", "a".repeat(32));
    let prompt = format!("Role: implementer\nRoute-Run: {id}\n\nImplement this fixture.");
    assert_eq!(run(&prompt).status.code(), Some(2));
    let directory = state.path().join("runs").join(&id);
    std::fs::create_dir_all(&directory).unwrap();
    let mut receipt = json!({
        "run_id":id, "role":"implement", "status":"refused", "exit_code":2,
        "refusal":"SpawnRefused", "ended":1.0,
        "error":"no eligible leg for 1m (effective 123): all candidates paused",
        "legs":[{"id":"available"}]
    });
    let record = directory.join("record.json");
    std::fs::write(&record, receipt.to_string()).unwrap();
    assert_eq!(run(&prompt).status.code(), Some(2));
    receipt["legs"] = json!([]);
    std::fs::write(&record, receipt.to_string()).unwrap();
    assert!(run(&prompt).status.success());
    receipt["error"] = json!("no eligible leg");
    std::fs::write(&record, receipt.to_string()).unwrap();
    assert!(run(&prompt).status.success());
}
