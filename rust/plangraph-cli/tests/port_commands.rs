use std::io::Write;
use std::process::{Command, Stdio};

#[cfg(unix)]
#[path = "../../test_support/python.rs"]
mod test_python;

/// Legacy review records keep valid effort evidence and tolerate unavailable optional transport.
#[cfg(unix)]
#[test]
fn legacy_review_effort_keeps_valid_evidence_and_tolerates_transport_failures() {
    let bin = tempfile::tempdir().unwrap();
    let plangraph = std::env::var_os("NEXTEST_BIN_EXE_plangraph")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_plangraph").into());
    std::os::unix::fs::symlink(plangraph, bin.path().join("plangraph")).unwrap();
    let output = test_python::command()
        .env("PATH", bin.path())
        .args([
            "-c",
            r#"
import os
import subprocess
from unittest.mock import patch
from plangraph.spawner.item_key import annotate_item

def annotate(role, decision):
    record = {"role": role}
    annotate_item(record, {"item_key": "demo:FIXTURE", "effort_decision": decision})
    assert record["item_key"] == "demo:FIXTURE", record
    return record.get("effort_decision")

assert annotate("review", "D-6804") == "D-6804"
assert annotate("review", "x" * 8192) is None
assert annotate("review", {"invalid": True}) is None
assert annotate("implement", "D-6804") is None
with patch.object(subprocess, "run", side_effect=subprocess.TimeoutExpired("plangraph", 10)):
    assert annotate("review", "D-6804") is None
os.environ["PATH"] = ""
assert annotate("review", "D-6804") is None
"#,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The cleanup caller consumes a boolean on stdout for both outcomes.
#[test]
fn review_cleanup_owner_prints_the_bridge_boolean() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("cancelled");
    for (role, expected) in [("review", "true\n"), ("implement", "false\n")] {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["review-cleanup-owner", role, "cancelled"])
            .arg(&marker)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
}

/// The overflow caller serializes an optional ref as a JSON string or null.
#[test]
fn overflow_placed_base_uses_the_transferred_ref_or_pinned_head() {
    let head = "a".repeat(40);
    for (input, expected) in [
        (r#""refs/heads/fixture""#, "refs/heads/fixture"),
        (r#""""#, head.as_str()),
        ("null", head.as_str()),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["overflow-placed-base", &head])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{expected}\n")
        );
    }
}
