use super::{binary, local_lane_environment, test_python};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::Duration,
};

/// An existing Python holder and the Rust admission subprocess serialize on the same inode.
#[test]
fn registration_waits_for_the_python_admission_lock() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let state = tempfile::tempdir().unwrap();
    let mut lock = test_python::command()
        .env("PYTHONPATH", root.join("src"))
        .arg("-c")
        .arg(
            r#"
import pathlib, sys
from plangraph.spawner.notify import inbox_lock
with inbox_lock(pathlib.Path(sys.argv[1]) / 'native-writer-admission'):
    print('locked', flush=True)
    sys.stdin.read()
"#,
        )
        .arg(state.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(lock.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready.trim(), "locked");
    let mut admission = local_lane_environment(&mut Command::new(binary::spawnd()))
        .args(["lane-admit", "--state"])
        .arg(state.path())
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        admission.stdin.take().unwrap(),
        "{}",
        json!({"card":{},"prompt":"","launch":{"record":{},"places":0}})
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let while_locked = admission.try_wait().unwrap();
    drop(lock.stdin.take());
    assert!(lock.wait().unwrap().success());
    let refused = admission.wait_with_output().unwrap();
    assert!(while_locked.is_none(), "{refused:?}");
    assert_eq!(refused.status.code(), Some(3));
    assert!(
        String::from_utf8_lossy(&refused.stderr).starts_with("no_writer_place:"),
        "{refused:?}"
    );
}

/// Invalid options never create the shared lock, even with an empty place budget.
#[test]
fn invalid_registration_does_not_touch_state() {
    let state = tempfile::tempdir().unwrap();
    let mut admission = Command::new(binary::spawnd())
        .args(["lane-admit", "--state"])
        .arg(state.path())
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        admission.stdin.take().unwrap(),
        "{}",
        json!({"card":{"push_ref":"main"},"prompt":"","launch":{"record":{},"places":0}})
    )
    .unwrap();
    let output = admission.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("push_ref must name refs/heads/"));
    assert_eq!(std::fs::read_dir(state.path()).unwrap().count(), 0);
}

/// A failed supervisor start settles the Rust registration before another writer can take its place.
#[test]
fn a_failed_start_returns_the_registered_place() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let path = state.path().join("runs/run-first/record.json");
    let launch = |id| {
        json!({
            "card":{"repo":repo.path(),"item_key":"demo:ONE"},
            "prompt":"Plan item: demo:ONE",
            "launch":{
                "record":{"run_id":id,"run_kind":"native-codex","role":"implement","status":"running"},
                "places":1,
            },
        })
    };
    let send = |body: Value| {
        let mut child = local_lane_environment(&mut Command::new(binary::spawnd()))
            .args(["lane-admit", "--state"])
            .arg(state.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        write!(child.stdin.take().unwrap(), "{body}").unwrap();
        child.wait_with_output().unwrap()
    };
    let first = send(launch("run-first"));
    assert!(first.status.success(), "{first:?}");
    let answer: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(answer["registration"][1], true);
    assert_eq!(answer["item_keys"], json!(["demo:ONE"]));
    assert_eq!(
        pg_spawnd::record_file::read_json(&path).unwrap(),
        answer["registration"][0]
    );
    assert_eq!(send(launch("run-second")).status.code(), Some(3));

    let mut failed = answer["registration"][0].clone();
    failed["status"] = json!("failed");
    failed["reason"] = json!("native worker launch failed");
    failed["exit_code"] = json!(6);
    failed["ended"] = json!(2);
    let abort = send(json!({"launch":{"abort":failed}}));
    assert!(abort.status.success(), "{abort:?}");
    assert_eq!(pg_spawnd::record_file::read_json(&path).unwrap(), failed);
    let next = send(launch("run-second"));
    assert!(next.status.success(), "{next:?}");
}
