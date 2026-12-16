use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

/// Run against a disposable ledger through the installed CLI entry point.
fn run(state: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .arg("probe-ledger")
        .arg("--state")
        .arg(state)
        .args(args)
        .output()
        .unwrap()
}

const FAILED: &[&str] = &[
    "record",
    "--leg",
    "test/Model",
    "--status",
    "failed",
    "--reason",
    "fixture",
];
const SERVED: &[&str] = &[
    "record",
    "--leg",
    "test/Model",
    "--status",
    "served",
    "--reason",
    "fixture",
];
const CREDIT: &[&str] = &["credit", "--provider", "test", "--usd", "6"];

/// The port accepts argparse-style equals options and retains equals within values.
#[test]
fn accepts_equals_options_in_the_ledger_cli() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("ledger=fixture.json");
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["probe-ledger", &format!("--state={}", path.display())])
        .args([
            "record",
            "--leg=test/Model=fixture",
            "--status",
            "served",
            "--reason=a=b",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let checked = run(
        &path,
        &["check", "--leg=test/Model=fixture", "--max-age-hours=1"],
    );
    assert!(checked.status.success(), "{checked:?}");
    let row: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(row["reason"], "a=b");
    assert_eq!(row["leg"], "test/Model=fixture");
}

/// Existing ledger bytes survive every operation when the state cannot be decoded.
#[test]
fn rejects_corrupt_ledgers_without_mutating_them() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("ledger.json");
    for contents in [
        b"{ unfinished".as_slice(),
        b"{\"legs\":[]}",
        b"null",
        b"\xff",
    ] {
        for args in [FAILED, CREDIT, &["check", "--leg", "test/Model"], &["dump"]] {
            fs::write(&path, contents).unwrap();
            let output = run(&path, args);
            assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
            assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains("ledger"));
            assert_eq!(fs::read(&path).unwrap(), contents);
        }
    }
}

/// Missing state initializes on write, with case-sensitive identities and preserved credits.
#[test]
fn records_failures_checks_freshness_and_dumps_credit() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("ledger.json");
    let read = |args: &[&str], code| {
        let output = run(&path, args);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(read(FAILED, 0)["test/Model"]["fails"], 1);
    assert_eq!(read(FAILED, 0)["test/Model"]["fails"], 2);
    assert_eq!(read(CREDIT, 0)["test"]["usd"], 6.0);
    assert!(read(CREDIT, 0)["test"]["as_of"].is_string());
    assert_eq!(read(SERVED, 0)["test/Model"]["fails"], 0);
    assert_eq!(
        read(&["check", "--leg", "test/Model"], 0)["status"],
        "served"
    );
    assert_eq!(
        read(&["check", "--leg", "test/model"], 2)["status"],
        "unknown"
    );
    let mut doc = read(&["dump"], 0);
    assert_eq!(doc["credits"]["test"]["usd"], 6.0);
    doc["legs"]["test/Model"]["at"] = "2020-01-01T00:00:00Z".into();
    fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    assert_eq!(
        read(&["check", "--leg", "test/Model"], 2)["status"],
        "stale"
    );
    let output = run(
        &path,
        &[
            "record",
            "--leg",
            "test/Model",
            "--status",
            "bad",
            "--reason",
            "fixture",
        ],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}
