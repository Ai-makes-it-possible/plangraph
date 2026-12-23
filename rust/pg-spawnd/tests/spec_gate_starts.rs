//! The spawner's writer starts outside a claim ask the Keeper's spec gate (PLAN-CLAIM-GATE).
#![cfg(unix)]
#[path = "common/binary.rs"]
mod binary;
mod common;
#[path = "../../test_support/spec_gate_keeper.rs"]
mod keeper;
use common::{ChildGuard, McpClient, TempDir};
use keeper::{gate_keeper, REFUSAL};
use serde_json::{json, Value};
use std::{io::Write, path::Path, process::Command, process::Output, process::Stdio};

/// A spawner command that reaches only the fake Keeper and no host configuration.
fn spawner(dir: &Path, url: &str) -> Command {
    let token = dir.join("token");
    std::fs::write(&token, "fixture-token").unwrap();
    let mut command = Command::new(binary::spawnd());
    command
        .env_remove("PLANGRAPH_SPAWN_ITEM")
        .env("XDG_CONFIG_HOME", dir.join("xdg"))
        .env("PG_URL", url)
        .env("PG_TOKEN_FILE", token);
    command
}

/// The one question the gate was sent.
fn question(asked: &std::sync::Mutex<Vec<String>>) -> Value {
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1, "{asked:?}");
    serde_json::from_str(&asked[0]).unwrap()
}

/// Run `verb` of the spawner with `request` on stdin.
fn answer(dir: &Path, url: &str, verb: &[&str], request: &Value) -> Output {
    let mut child = spawner(dir, url)
        .args(verb)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// Native lane admission of `card` for a brief that names `demo:BARE`.
fn lane_admit(dir: &Path, url: &str, card: Value) -> Output {
    let state = dir.join("state");
    let verb = ["lane-admit", "--state", state.to_str().unwrap()];
    let request = json!({"prompt":"Plan item: demo:BARE\n", "card":card});
    answer(dir, url, &verb, &request)
}

/// Record a finished writer round of `demo:BARE`, so the next request is a fix round.
fn earlier_round(state: &Path) {
    let run = state.join("runs/run-earlier");
    std::fs::create_dir_all(&run).unwrap();
    let record = json!({"run_id":"run-earlier", "role":"implement", "item_key":"demo:BARE",
        "writer_round":1, "status":"completed", "ended":1.0});
    std::fs::write(run.join("record.json"), record.to_string()).unwrap();
}

#[test]
fn lane_admission_of_a_native_writer_asks_the_gate() {
    let dir = TempDir::new();
    let (url, asked) = gate_keeper(true);
    let card = json!({"item_key":"demo:BARE", "item":"demo:UNUSED"});
    let output = lane_admit(dir.path(), &url, card);
    assert!(!output.status.success(), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(REFUSAL), "{error}");
    // The unused alias is never asked.
    assert_eq!(
        question(&asked),
        json!({"keys":["demo:BARE"],"path":"spawner"})
    );
}

#[test]
fn a_native_launch_receipt_carries_the_notice() {
    let dir = TempDir::new();
    let (url, _asked) = gate_keeper(false);
    let output = lane_admit(dir.path(), &url, json!({}));
    let line = format!("spec gate notice: {REFUSAL}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && error.contains(&line),
        "{output:?}"
    );
    let card: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(card["spec_gate_notice"], json!([line]));
    assert_eq!(card["spec_gate_asked"], json!(["demo:BARE"]));
    let request = json!({"profile":{}, "card":card, "places":1});
    let output = answer(
        dir.path(),
        &url,
        &["native-writer-policy", "record"],
        &request,
    );
    let fields: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(fields["spec_gate_notice"], json!([line]), "{output:?}");
}

#[test]
fn a_native_fix_round_is_not_asked() {
    let dir = TempDir::new();
    let (url, asked) = gate_keeper(true);
    earlier_round(&dir.path().join("state"));
    let output = lane_admit(dir.path(), &url, json!({"item_key":"demo:BARE"}));
    assert!(output.status.success(), "{output:?}");
    assert!(asked.lock().unwrap().is_empty());
}

#[test]
fn a_fix_round_with_an_added_key_is_asked_about_that_key() {
    let dir = TempDir::new();
    let (url, asked) = gate_keeper(true);
    earlier_round(&dir.path().join("state"));
    let card = json!({"item_key":"demo:BARE", "item_keys":["demo:BARE", "demo:ADDED"]});
    let output = lane_admit(dir.path(), &url, card);
    assert!(!output.status.success(), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("needs_spec: demo:ADDED:"), "{error}");
    assert_eq!(
        question(&asked),
        json!({"keys":["demo:ADDED"],"path":"spawner"})
    );
}

/// A computer the launch was forwarded to asks only what the card has no answer for.
#[test]
fn a_forwarded_card_is_asked_only_for_what_it_has_no_answer_to() {
    let dir = TempDir::new();
    let (url, asked) = gate_keeper(true);
    let answered = json!({"item_key":"demo:BARE", "spec_gate_asked":["demo:BARE"]});
    let output = lane_admit(dir.path(), &url, answered.clone());
    assert!(output.status.success(), "{output:?}");
    assert!(asked.lock().unwrap().is_empty());
    // A worker without a Keeper starts an unanswered key and says so in the record.
    let card = json!({"item_key":"demo:BARE", "item_keys":["demo:BARE", "demo:OPEN"],
        "spec_gate_asked":["demo:BARE"]});
    let state = dir.path().join("state");
    let output = spawner(dir.path(), "")
        .env_remove("PG_URL")
        .args(["lane-admit", "--state"])
        .arg(&state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            let request = json!({"prompt":"Plan item: demo:BARE\n", "card":card});
            let input = request.to_string();
            child.stdin.take().unwrap().write_all(input.as_bytes())?;
            child.wait_with_output()
        })
        .unwrap();
    let card: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        card["spec_gate_notice"],
        json!(["spec gate: unknown (no Keeper here for demo:OPEN); the start goes on"]),
        "{output:?}"
    );
}

/// An MCP native writer is asked before the adapter can place it on another computer.
#[test]
fn an_mcp_native_spawn_is_asked_where_it_enters() {
    for refuses in [true, false] {
        let state = TempDir::new();
        let (url, asked) = gate_keeper(refuses);
        let socket = state.path().join("socket");
        let sent = state.path().join("sent");
        let route = state.path().join("route");
        pg_worker_core::executable_test_support::write_executable(
            &route,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s' \
                 '{{\"run_id\":\"run-sent\",\"status\":\"running\",\"host\":\"worker\"}}'\n",
                sent.display()
            ),
        );
        let child = spawner(state.path(), &url)
            .args(["serve", "--no-scope", "--socket"])
            .arg(&socket)
            .arg("--state")
            .arg(state.path())
            .env("PG_SPAWND_ADAPTER", &route)
            .spawn()
            .unwrap();
        let _guard = ChildGuard { child };
        let mut client = McpClient::connect(&socket);
        client.initialize();
        // The caller's own claim of an answer counts for nothing where the launch enters.
        let card = json!({"run_kind":"native-codex", "repo":state.path(),
            "item_key":"demo:BARE", "spec_gate_asked":["demo:BARE"]});
        let reply: Value = client.request(
            "tools/call",
            json!({"name":"plangraph_agent_spawn", "arguments":{
                "role":"implement", "prompt":"Plan item: demo:BARE\n", "card":card}}),
        );
        assert_eq!(
            question(&asked),
            json!({"keys":["demo:BARE"],"path":"spawner"})
        );
        if refuses {
            assert!(reply.to_string().contains(REFUSAL), "{reply}");
            assert!(!sent.exists(), "a refused writer was sent");
        } else {
            let sent = std::fs::read_to_string(&sent).unwrap_or_else(|_| panic!("{reply}"));
            assert!(
                sent.contains(r#""spec_gate_asked":["demo:BARE"]"#),
                "{sent}"
            );
            assert!(sent.contains("spec gate notice: needs_spec"), "{sent}");
        }
    }
}

#[test]
fn an_mcp_writer_spawn_asks_the_gate_before_route_and_launch() {
    let state = TempDir::new();
    let (url, asked) = gate_keeper(true);
    let socket = state.path().join("socket");
    let routed = state.path().join("routed");
    let route = state.path().join("route");
    pg_worker_core::executable_test_support::write_executable(
        &route,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", routed.display()),
    );
    let child = spawner(state.path(), &url)
        .args(["serve", "--no-scope", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(state.path())
        .env("PG_SPAWND_ADAPTER", &route)
        .spawn()
        .unwrap();
    let _guard = ChildGuard { child };
    let mut client = McpClient::connect(&socket);
    client.initialize();
    let mut spawn = |extra: Value| -> Value {
        let mut arguments = json!({"role":"implement", "prompt":"Plan item: demo:BARE\n",
            "card":{"estimate_tokens":1000}, "wait_seconds":1});
        for (name, value) in extra.as_object().unwrap() {
            arguments[name] = value.clone();
        }
        client.request(
            "tools/call",
            json!({"name":"plangraph_agent_spawn", "arguments":arguments}),
        )
    };
    // A refused parameter and a preview ask nothing.
    let reply = spawn(json!({"override_reason":"unsupported here"}));
    assert!(reply.to_string().contains("override_reason"), "{reply}");
    spawn(json!({"dry_run":true}));
    assert!(asked.lock().unwrap().is_empty());
    let _ = std::fs::remove_file(&routed);
    for extra in [json!({}), json!({"cwd":state.path()})] {
        asked.lock().unwrap().clear();
        let reply = spawn(extra);
        let message = reply["error"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}"));
        assert!(message.starts_with(REFUSAL), "{reply}");
        assert!(!routed.exists(), "no route may run");
        assert_eq!(
            question(&asked),
            json!({"keys":["demo:BARE"],"path":"spawner"})
        );
    }
    // A fix round of recorded work goes to its route without a question.
    earlier_round(state.path());
    asked.lock().unwrap().clear();
    let reply = spawn(json!({"card":{"estimate_tokens":1000, "item_key":"demo:BARE"}}));
    assert!(!reply.to_string().contains(REFUSAL), "{reply}");
    assert!(asked.lock().unwrap().is_empty());
}
