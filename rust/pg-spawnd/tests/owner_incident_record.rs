//! The production native writer record bridge projects only verified incident exceptions.
#![cfg(unix)]

use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Command, Stdio},
};

/// Registration keeps the validated exception and counts it once on the run record.
#[test]
fn native_record_requires_and_counts_verified_owner_incidents() {
    let fixture = tempfile::tempdir().unwrap();
    let program = fixture.path().join("plangraph");
    write_private_executable(
        &program,
        r#"#!/bin/sh
[ "$1 $2 $3" = "batch admit --record-owner-incident" ] || exit 1
IFS= read -r card
case "$card" in
    *'"decision_id":"D-9"'*) printf '%s\n' '{"batch_exception":{"reason":"owner_incident","decision_id":"D-9"},"batch_exception_count":1}' ;;
    *) printf '%s\n' 'batch_size: missing incident decision' >&2; exit 2 ;;
esac
"#,
    );
    let exception = json!({"reason":"owner_incident","decision_id":"D-9"});
    for (requested, accepted) in [(Some("D-9"), true), (Some("D-8"), false), (None, true)] {
        let mut card = json!({"item_keys":["demo:INCIDENT"], "repo":fixture.path(),
                              "run_kind":"native-codex", "lane_admitted":true});
        if let Some(id) = requested {
            card["batch_exception"] = json!({"reason":"owner_incident","decision_id":id});
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .args(["native-writer-policy", "record"])
            .env("PATH", fixture.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(
            child.stdin.take().unwrap(),
            "{}",
            json!({"places":1,"card":card})
        )
        .unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(
            output.status.success(),
            accepted,
            "{requested:?}: {output:?}"
        );
        if accepted {
            let record: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(record["writer_places"], 1);
            if requested.is_some() {
                assert_eq!(record["batch_exception"], exception);
                assert_eq!(record["batch_exception_count"], 1);
            } else {
                assert!(record.get("batch_exception").is_none());
                assert!(record.get("batch_exception_count").is_none());
            }
        }
    }
}
