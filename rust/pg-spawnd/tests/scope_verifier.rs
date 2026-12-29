//! Exercise the built-in verifier and the native steer entry point with synthetic Keeper reads.
#![cfg(unix)]

#[path = "common/binary.rs"]
mod binary;
mod common;
#[path = "../../test_support/python.rs"]
mod test_python;

#[path = "scope_verifier/guards.rs"]
mod guards;
#[path = "common/scope_keeper.rs"]
mod scope_keeper;

use pg_worker_core::executable_test_support::write_ready_script;
use scope_keeper::Keeper;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    net::TcpListener,
    path::Path,
    process::{Command, Output, Stdio},
};

const RUN: &str = "run-fixture";

fn send(command: &mut Command, input: Value) -> Output {
    send_raw(command, format!("{input}\n").as_bytes())
}

fn send_raw(command: &mut Command, input: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn spawnd(root: &Path) -> Command {
    let mut command = Command::new(binary::spawnd());
    command
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin");
    command
}

fn verifier(root: &Path) -> Command {
    let mut command = spawnd(root);
    command.arg("verify-writer-scope");
    command
}

fn claim(key: &str, epoch: u64, run: Option<&str>) -> Value {
    let mut row = json!({"key":key,"state":"claimed","claimed_by":"fixture-parent",
        "epoch":epoch,"claim_binding_epoch":epoch,"lease_until":"2099-01-01T00:00:00Z"});
    if let Some(run) = run {
        row["claim_run_id"] = json!(run);
    }
    row
}

fn check_reply(output: &Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn legacy_builtin_preserves_holder_check_and_command_contract() {
    let root = tempfile::tempdir().unwrap();
    for (row, expected) in [
        (json!({"state":"claimed","claimed_by":"fixture-parent"}), 0),
        (json!({"state":"claimed","claimed_by":"other-parent"}), 2),
        (json!({"state":"open","claimed_by":"fixture-parent"}), 2),
    ] {
        let keeper = Keeper::serve(vec![("200 OK".into(), row)]);
        let mut command = verifier(root.path());
        keeper.configure(&mut command, root.path());
        let output = send(
            &mut command,
            json!({"parent":"fixture-parent","items":["demo:ONE"]}),
        );
        assert_eq!(output.status.code(), Some(expected), "{output:?}");
        if expected == 0 {
            assert_eq!(check_reply(&output), json!({"ok":true}));
        } else {
            assert!(output.stdout.is_empty());
            assert!(String::from_utf8_lossy(&output.stderr)
                .contains("not claimed by the native writer parent"));
        }
        assert!(keeper.server.join().unwrap()[0]
            .to_ascii_lowercase()
            .starts_with("get /v1/show?key=demo%3aone&fmt=json "));
    }
    let invalid = send(
        &mut verifier(root.path()),
        json!({"parent":"fixture-parent","items":[]}),
    );
    assert_eq!(invalid.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("needs the writer parent and item keys")
    );
}

#[test]
fn version_one_returns_exact_roster_and_explicit_bindings() {
    let root = tempfile::tempdir().unwrap();
    let keeper = Keeper::serve(vec![(
        "200 OK".into(),
        json!({"claims":[
            claim("demo:ONE", 7, Some("run-parent")), claim("demo:TWO", 19, None)
        ]}),
    )]);
    let mut command = verifier(root.path());
    keeper.configure(&mut command, root.path());
    let output = send(
        &mut command,
        json!({"parent":"fixture-parent","items":["demo:ONE","demo:TWO"],"evidence_version":1}),
    );
    assert_eq!(
        check_reply(&output),
        json!({"ok":true,"evidence_version":1,"grants":[
            {"key":"demo:ONE","claimed_by":"fixture-parent","epoch":7,"binding":{"kind":"bound","run_id":"run-parent"}},
            {"key":"demo:TWO","claimed_by":"fixture-parent","epoch":19,"binding":{"kind":"unbound"}}
        ]})
    );
    let requests = keeper.server.join().unwrap();
    let [request] = requests.as_slice() else {
        panic!("one claim view: {requests:?}")
    };
    let request = request.to_ascii_lowercase();
    assert!(
        request.contains("claim_roster=1")
            && request.contains("key=demo%3aone")
            && request.contains("key=demo%3atwo"),
        "{request}"
    );
}

#[test]
fn version_one_refuses_ambiguous_or_malformed_grants() {
    let root = tempfile::tempdir().unwrap();
    for (field, replacement) in [
        ("claim_binding_epoch", None),
        ("claim_binding_epoch", Some(json!(8))),
        ("claim_binding_epoch", Some(json!("7"))),
        ("claim_run_id", Some(Value::Null)),
        ("claim_run_id", Some(json!(true))),
        ("claim_run_id", Some(json!("invalid run"))),
        ("epoch", Some(json!(0))),
        ("key", Some(json!("demo:OTHER"))),
        ("lease_until", Some(json!("2000-01-01T00:00:00Z"))),
    ] {
        let mut row = claim("demo:ONE", 7, None);
        if let Some(value) = replacement {
            row[field] = value;
        } else {
            row.as_object_mut().unwrap().remove(field);
        }
        let keeper = Keeper::serve(vec![("200 OK".into(), json!({"claims":[row]}))]);
        let mut command = verifier(root.path());
        keeper.configure(&mut command, root.path());
        let output = send(
            &mut command,
            json!({"parent":"fixture-parent","items":["demo:ONE"],"evidence_version":1}),
        );
        assert_eq!(output.status.code(), Some(2), "{field}: {output:?}");
        assert!(output.stdout.is_empty());
        assert_eq!(keeper.server.join().unwrap().len(), 1);
    }
    let version = send(
        &mut verifier(root.path()),
        json!({"parent":"fixture-parent","items":["demo:ONE"],"evidence_version":2}),
    );
    assert_eq!(version.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&version.stderr).contains("unsupported scope evidence version"));
}

#[test]
fn a_redirect_cannot_supply_a_grant_or_reach_the_second_address() {
    let root = tempfile::tempdir().unwrap();
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    let keeper = Keeper::serve(vec![(
        format!(
            "307 Temporary Redirect\r\nLocation: http://{}/redirected",
            target.local_addr().unwrap()
        ),
        json!({"claims":[claim("demo:ONE", 7, None)]}),
    )]);
    let mut command = verifier(root.path());
    keeper.configure(&mut command, root.path());
    let output = send(
        &mut command,
        json!({"parent":"fixture-parent","items":["demo:ONE"],"evidence_version":1}),
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    keeper.server.join().unwrap();
    target.set_nonblocking(true).unwrap();
    assert_eq!(
        target.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn seed_run(root: &Path) -> std::path::PathBuf {
    let state = root.join("state");
    let directory = state.join("runs").join(RUN);
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join("record.json"),
        json!({"run_id":RUN,"run_kind":"native-codex",
        "host":"fixture-host","status":"running","keeper_parent_principal":"fixture-parent",
        "item_key":"demo:ORIGINAL"})
        .to_string(),
    )
    .unwrap();
    state
}

fn steer(root: &Path) -> Command {
    let mut command = spawnd(root);
    command
        .args(["steer-local", RUN, "--state"])
        .arg(seed_run(root))
        .arg("--scope-json");
    command
}

fn steer_request() -> Value {
    json!({"message":"add scope","decision":"D-1","add_items":["demo:ONE"]})
}

#[test]
fn native_builtin_uses_the_verifier_with_its_legacy_decision() {
    let root = tempfile::tempdir().unwrap();
    let keeper = Keeper::serve(vec![(
        "200 OK".into(),
        json!({"state":"claimed","claimed_by":"fixture-parent"}),
    )]);
    let mut command = steer(root.path());
    keeper.configure(&mut command, root.path());
    assert_eq!(
        check_reply(&send(&mut command, steer_request()))["ok"],
        true
    );
    assert_eq!(keeper.server.join().unwrap().len(), 1);
}

#[test]
fn configured_legacy_approval_and_veto_are_authoritative() {
    let root = tempfile::tempdir().unwrap();
    write_ready_script(
        root.path(),
        "approve",
        "#!/bin/sh\ncat >/dev/null\nprintf '{\"ok\":true}'\n",
    );
    write_ready_script(
        root.path(),
        "deny",
        "#!/bin/sh\ncat >/dev/null\nprintf 'fixture adapter veto' >&2\nexit 2\n",
    );
    let mut approval = steer(root.path());
    approval.env("PG_SPAWND_ADAPTER", root.path().join("approve"));
    assert_eq!(
        check_reply(&send(&mut approval, steer_request()))["ok"],
        true
    );

    // A usable direct grant would approve this scope if the configured veto were bypassed.
    write_ready_script(
        root.path(),
        "curl",
        &format!(
            "#!/bin/sh\ncat >/dev/null\nprintf '%s200' '{}'\n",
            claim("demo:ONE", 7, None)
        ),
    );
    let credential = root.path().join("synthetic-access");
    fs::write(&credential, "fixture-access").unwrap();
    let with_credential = || {
        let mut command = steer(root.path());
        command
            .env("PATH", format!("{}:/usr/bin:/bin", root.path().display()))
            .env("PG_URL", "http://127.0.0.1")
            .env("PG_TOKEN_FILE", &credential);
        command
    };
    assert_eq!(
        check_reply(&send(&mut with_credential(), steer_request()))["ok"],
        true
    );
    let reply = check_reply(&send(
        with_credential().env("PG_SPAWND_ADAPTER", root.path().join("deny")),
        steer_request(),
    ));
    assert_eq!(reply["ok"], false);
    assert!(reply["error"]
        .as_str()
        .unwrap()
        .contains("fixture adapter veto"));
}

#[test]
fn python_compatibility_entry_keeps_working_before_the_new_binary_install() {
    let root = tempfile::tempdir().unwrap();
    let keeper = Keeper::serve(vec![(
        "200 OK".into(),
        json!({"state":"claimed","claimed_by":"fixture-parent"}),
    )]);
    if let Some(old) = std::env::var_os("SCOPE_FIXTURE_OLD_SPAWND") {
        std::os::unix::fs::symlink(old, root.path().join("pg-spawnd")).unwrap();
    } else {
        write_ready_script(root.path(), "pg-spawnd", "#!/bin/sh\nexit 72\n");
    }
    let mut command = test_python::command();
    command
        .env("HOME", root.path())
        .env("PATH", format!("{}:/usr/bin:/bin", root.path().display()))
        .env(
            "PYTHONPATH",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src"),
        )
        .args(["-m", "plangraph.spawner.cli", "verify-writer-scope"]);
    keeper.configure(&mut command, root.path());
    assert_eq!(
        check_reply(&send(
            &mut command,
            json!({"parent":"fixture-parent","items":["demo:ONE"]})
        )),
        json!({"ok":true})
    );
    assert_eq!(keeper.server.join().unwrap().len(), 1);
}
