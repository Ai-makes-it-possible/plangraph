#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::git_test_support;
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Submit one native preflight operation and collect its status and diagnostic.
fn ci_data(operation: &str, input: serde_json::Value) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["ci", "data", operation])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "{input}").unwrap();
    child.wait_with_output().unwrap()
}

/// Run Git in the fixture with the checkout's production hooks isolated.
fn git(root: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(root).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Commit one fixture file and return its revision.
fn commit(root: &Path, path: &str, contents: &str) -> String {
    std::fs::write(root.join(path), contents).unwrap();
    git(root, &["add", path]);
    git(root, &["commit", "-qm", "fixture"]);
    git(root, &["rev-parse", "HEAD"])
}

#[test]
fn preflight_keeps_failed_family_command_and_error() {
    let output = ci_data(
        "preflight-failure",
        json!({
            "family": "rust",
            "command": ["cargo", "clippy", "-p", "fixture"],
            "error": "PermissionError: permission denied"
        }),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let line: String = serde_json::from_slice(&output.stdout).unwrap();
    assert!(line.contains("rust: FAIL"), "{line}");
    assert!(line.contains("cargo clippy -p fixture"), "{line}");
    assert!(
        line.contains("PermissionError: permission denied"),
        "{line}"
    );
}

#[test]
fn preflight_scrub_uses_merged_main_and_keeps_new_branch_hits() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-qb", "main"]);
    commit(root, "base.txt", "base\n");
    git(root, &["switch", "-qc", "lane"]);
    let remote = commit(root, "lane.txt", "lane\n");
    git(root, &["switch", "-q", "main"]);
    let word = "synthetic-restricted-fixture";
    let main = commit(root, "upstream.txt", word);
    let main_tip = commit(root, "later.txt", "upstream continued");
    git(root, &["update-ref", "refs/remotes/origin/main", &main_tip]);
    git(root, &["switch", "-q", "lane"]);
    let before = commit(root, "before.txt", "branch continued");
    let output = ci_data(
        "preflight-scrub-base",
        json!({"root": root, "base": remote, "head": before}),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<String>(&output.stdout).unwrap(),
        remote
    );
    git(root, &["merge", "-q", "--no-ff", &main, "-m", "refresh"]);
    let merged = git(root, &["rev-parse", "HEAD"]);
    let added = commit(root, "added.txt", word);
    let words = root.join("words.txt");
    std::fs::write(&words, word).unwrap();
    let scanner =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/split/scrub_check.py");
    for (head, expected) in [(&merged, 0), (&added, 1)] {
        let output = ci_data(
            "preflight-scrub-base",
            json!({"root": root, "base": remote, "head": head}),
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let base: String = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(base, main);
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).trim(),
            format!("preflight scrub base {main}")
        );
        let scan = test_python::command()
            .current_dir(root)
            .arg(&scanner)
            .args([".", "--base", &base, "--head", head, "--words"])
            .arg(&words)
            .output()
            .unwrap();
        let out = String::from_utf8(scan.stdout).unwrap();
        assert!(!out.contains(word));
        assert_eq!(scan.status.code(), Some(expected), "{out}");
        assert_eq!(out.contains("added.txt:1: private-word"), expected == 1);
    }
}

#[test]
fn manifest_only_preflight_does_not_inherit_a_checkout_binding() {
    let root = tempfile::tempdir().unwrap();
    let input = json!([root.path(), "HEAD", "HEAD", {
        "PLANGRAPH_PREFLIGHT_BINDING": "another checkout",
        "PATH": "fixture-path",
    }]);
    let result = ci_data("preflight-begin", input.clone());
    assert!(result.status.success(), "{result:?}");
    let environment: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(environment, json!({ "PATH": "fixture-path" }));

    std::fs::write(root.path().join(".git"), "malformed metadata").unwrap();
    let result = ci_data("preflight-begin", input);
    assert!(!result.status.success(), "{result:?}");
}

#[test]
fn preflight_comparison_can_leave_either_ref_unresolved() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-qb", "main"]);
    let head = commit(root, "file", "text\n");
    for (base, candidate) in [("missing", "HEAD"), ("HEAD", "missing")] {
        let result = ci_data("preflight-begin", json!([root, base, candidate, {}]));
        assert!(result.status.success(), "{result:?}");
        let env: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        let binding: serde_json::Value =
            serde_json::from_str(env["PLANGRAPH_PREFLIGHT_BINDING"].as_str().unwrap()).unwrap();
        let resolved = |name| {
            if name == "HEAD" {
                json!(head)
            } else {
                serde_json::Value::Null
            }
        };
        assert_eq!(binding["base"], resolved(base));
        assert_eq!(binding["head"], resolved(candidate));
        assert_eq!(binding["checkout"], head);
    }
}

#[test]
fn policy_command_rejects_missing_or_nonstrings_without_probing_the_cwd() {
    for input in [
        serde_json::Value::Null,
        json!(""),
        json!({"root": "."}),
        json!(42),
    ] {
        let result = ci_data("preflight-policy-command", input);
        assert!(
            !result.status.success() && result.stdout.is_empty(),
            "{result:?}"
        );
        assert!(String::from_utf8_lossy(&result.stderr).contains("requires a checkout path"));
    }
}

#[cfg(windows)]
#[test]
fn ordinary_forwarder_kills_the_windows_check_tree_when_its_caller_times_out() {
    let root = tempfile::tempdir().unwrap();
    let output = test_python::command()
        .arg("-c")
        .arg(r#"
import json
import os
from pathlib import Path
import subprocess
import sys
import time

root = Path(sys.argv[2])
child = 'from pathlib import Path; import time; time.sleep(2); Path("survived").touch()'
parent = 'import subprocess, sys, time; subprocess.Popen([sys.executable, "-c", sys.argv[1]]); print("started", flush=True); time.sleep(10)'
argv = [sys.argv[1], "ci", "preflight-process", sys.executable, "-c", parent, child]
started = time.monotonic()
try:
    subprocess.run(argv, input=json.dumps([str(root), dict(os.environ), 0.8, os.getpid()]),
                   capture_output=True, text=True, timeout=0.8, check=True)
    raise AssertionError("the check never timed out")
except subprocess.TimeoutExpired as error:
    assert "started" in str(error.stdout), error
assert time.monotonic() - started < 2
time.sleep(2)
assert not (root / "survived").exists()
"#)
        .arg(env!("CARGO_BIN_EXE_plangraph"))
        .arg(root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}
