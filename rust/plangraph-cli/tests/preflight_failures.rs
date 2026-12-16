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
