use super::*;
use pg_worker_core::executable_test_support::write_private_executable;
use prerequisite_fixture::spec_command;
use std::process::Command;

struct Fixture(tempfile::TempDir);

impl Fixture {
    /// Commit a card and a spec, then leave the tracked spec deleted locally.
    fn new() -> Self {
        let fixture = Self(fixture_repo());
        let root = fixture.0.path();
        fs::create_dir_all(root.join("docs/specs")).unwrap();
        fs::write(root.join("docs/specs/LANDED.md"), "landed").unwrap();
        fs::write(root.join("docs/specs/CARD.card.yaml"), "{}").unwrap();
        fixture.git(&["add", "docs"]);
        fixture.git(&["commit", "-qm", "spec inputs"]);
        fixture.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        fixture.git(&[
            "remote",
            "add",
            "origin",
            "https://github.com/example/fixture.git",
        ]);
        fs::remove_file(root.join("docs/specs/LANDED.md")).unwrap();
        fs::write(root.join("docs/specs/DRAFT.md"), "untracked").unwrap();
        fixture
    }

    /// Apply a change to this fixture's Git repository.
    fn git(&self, args: &[&str]) {
        assert!(Command::new("git")
            .current_dir(self.0.path())
            .envs([
                ("GIT_AUTHOR_NAME", "Fixture"),
                ("GIT_AUTHOR_EMAIL", "fixture@example.test"),
                ("GIT_COMMITTER_NAME", "Fixture"),
                ("GIT_COMMITTER_EMAIL", "fixture@example.test"),
            ])
            .args(args)
            .status()
            .unwrap()
            .success());
    }

    /// Exercise the real CLI and capture every forge endpoint it attempts.
    fn check(&self, keys: &[&str], forge: &str) -> Output {
        let root = self.0.path();
        let gh = root.join("gh");
        write_private_executable(
            gh,
            format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> calls\n{forge}\n"),
        );
        let path = std::env::join_paths(std::iter::once(root.to_owned()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        spec_command(root, &["batch", "check"])
            .args(keys)
            .env("PATH", path)
            .output()
            .unwrap()
    }
}

/// Main is authoritative even when the worktree deletes the path.
#[test]
fn batch_check_refuses_main_spec() {
    let fixture = Fixture::new();
    let result = fixture.check(&["plangraph:LANDED"], "exit 9");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("docs/specs/LANDED.md"));
    assert!(!fixture.0.path().join("calls").exists());
}

/// A rename away from the path still occupies a slot, including in drafts targeting other branches.
#[test]
fn batch_check_refuses_open_pr_spec() {
    let fixture = Fixture::new();
    let result = fixture.check(&["RENAME"], r#"
case "$*" in
*'pulls?state=open&per_page=100') printf '%s\n' '[{"number":7,"head":{"sha":"0000000000000000000000000000000000000001"},"base":{"sha":"0000000000000000000000000000000000000002"}}]' '[{"number":9,"draft":true,"head":{"sha":"0000000000000000000000000000000000000001"},"base":{"ref":"other","sha":"0000000000000000000000000000000000000002"}}]' ;;
*'pulls/7/files?'*) echo '[{"filename":"docs/specs/RENAME.card.yaml","status":"added"}]' ;;
*'pulls/9/files?'*) printf '%s\n' '[{"filename":"docs/specs/NEW.md","previous_filename":"docs/specs/RENAME.md","status":"renamed"}]' '[{"filename":"docs/specs/NEIGHBOR.md","status":"removed"}]' ;;
*'pulls/7') echo '{"changed_files":1,"state":"open","head":{"sha":"0000000000000000000000000000000000000001"},"base":{"sha":"0000000000000000000000000000000000000002"}}' ;;
*'pulls/9') echo '{"changed_files":2,"state":"open","head":{"sha":"0000000000000000000000000000000000000001"},"base":{"sha":"0000000000000000000000000000000000000002"}}' ;;
*) exit 9 ;;
esac"#);
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert!(
        error.contains("PR #9") && error.contains("docs/specs/RENAME.md"),
        "{error}"
    );
}

/// Local drafts, card files and neighboring names leave both candidates clear.
#[test]
fn batch_check_accepts_clear_keys() {
    let fixture = Fixture::new();
    let result = fixture.check(
        &["DRAFT", "plangraph:CARD"],
        r#"
case "$*" in
*'pulls?state=open&per_page=100') echo '[{"number":4,"head":{"sha":"0000000000000000000000000000000000000001"},"base":{"sha":"0000000000000000000000000000000000000002"}}]' ;;
*'pulls/4/files?'*) echo '[{"filename":"docs/specs/DRAFT-OTHER.md","status":"added"}]' ;;
*'pulls/4') echo '{"changed_files":1,"state":"open","head":{"sha":"0000000000000000000000000000000000000001"},"base":{"sha":"0000000000000000000000000000000000000002"}}' ;;
*) exit 9 ;;
esac"#,
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        fs::read_to_string(fixture.0.path().join("calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
}

/// Invalid input and missing or incomplete evidence prevent launch without raw forge errors.
#[test]
fn batch_check_refuses_incomplete_evidence() {
    let fixture = Fixture::new();
    for key in ["another:VALID", "../INVALID"] {
        let result = fixture.check(&["VALID", key], "exit 9");
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("key"));
    }
    assert!(!fixture.0.path().join("calls").exists());
    for (forge, stage) in [
        ("exit 0", "open pull requests"),
        ("echo 'private diagnostic' >&2; exit 9", "open pull requests"),
        ("case \"$*\" in *files*) echo '[]';; *pulls/8) echo '{\"changed_files\":3001}';; *) echo '[{\"number\":8}]';; esac", "PR #8"),
        ("case \"$*\" in *files*) echo '[{\"filename\":\"other\",\"status\":\"added\"}]'; exit 9;; *pulls/8) echo '{\"changed_files\":2}';; *) echo '[{\"number\":8}]';; esac", "PR #8"),
    ] {
        let result = fixture.check(&["VALID"], forge);
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && error.contains(stage), "{error}");
        assert!(!error.contains("private diagnostic"));
    }
    fixture.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    let result = fixture.check(&["VALID"], "exit 9");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("origin/main"));
}

/// Missing, malformed, or moving observations cannot clear an otherwise empty file list.
#[test]
fn batch_check_refuses_unknown_or_changed_pull_identity() {
    use serde_json::{json, Value};
    let fixture = Fixture::new();
    let identity = json!({
        "number": 8, "changed_files": 0, "state":"open",
        "head": {"sha": "1".repeat(40)}, "base": {"sha": "2".repeat(40)}
    });
    let check = |field: &str, in_list: bool, value: Value| {
        let mut listed = identity.clone();
        let mut detail = identity.clone();
        let pull = if in_list { &mut listed } else { &mut detail };
        *pull.pointer_mut(field).unwrap() = value;
        let forge = format!(
            "case \"$*\" in *files*) echo '[]';; *pulls/8) echo '{detail}';; *) echo '[{listed}]';; esac"
        );
        fixture.check(&["CLEAR"], &forge)
    };
    let unchanged = check("/state", false, json!("open"));
    assert!(unchanged.status.success(), "{unchanged:?}");
    for (field, in_list, value, stage) in [
        ("/head/sha", true, json!(7), "listed revision unavailable"),
        ("/base/sha", true, json!(7), "listed revision unavailable"),
        ("/state", false, Value::Null, "detail state unavailable"),
        (
            "/head/sha",
            false,
            Value::Null,
            "detail revision unavailable",
        ),
        (
            "/base/sha",
            false,
            Value::Null,
            "detail revision unavailable",
        ),
        (
            "/head/sha",
            false,
            json!("3".repeat(40)),
            "changed during file observation",
        ),
        (
            "/base/sha",
            false,
            json!("3".repeat(40)),
            "changed during file observation",
        ),
        (
            "/state",
            false,
            json!("closed"),
            "changed during file observation",
        ),
        (
            "/changed_files",
            false,
            json!(1),
            "file list is capped or inconsistent",
        ),
    ] {
        let out = check(field, in_list, value);
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && error.contains(&format!("PR #8 {stage}")),
            "{field}: {out:?}"
        );
    }
}

/// A list at the forge's cap is unavailable even when its count matches the detail response.
#[test]
fn batch_check_refuses_files_at_the_api_cap() {
    let fixture = Fixture::new();
    let files: Vec<_> = (0..3000)
        .map(|n| {
            serde_json::json!({
                "filename": format!("unrelated/file-{n}.md"), "status": "added"
            })
        })
        .collect();
    fs::write(
        fixture.0.path().join("files.json"),
        serde_json::to_vec(&files).unwrap(),
    )
    .unwrap();
    let pull = serde_json::json!({
        "number": 8, "changed_files": files.len(), "state": "open",
        "head": {"sha": "1".repeat(40)}, "base": {"sha": "2".repeat(40)}
    });
    let forge = format!(
        "case \"$*\" in *files*) cat files.json;; *pulls/8) echo '{pull}';; *) echo '[{pull}]';; esac"
    );
    let result = fixture.check(&["CLEAR"], &forge);
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && error.contains("PR #8 file list is capped"),
        "{error}"
    );
}
