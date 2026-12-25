//! The commit gate puts no line ceiling on a Hand-Edit and still keeps it off auth/door paths.

#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::git_test_support;
use std::path::{Path, PathBuf};

const WRITER: &str = "base\n\nWriter: gpt-6.2-sol fixture";

fn git(root: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(root).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Commit `before` as the base and `after` as a Hand-Edit, then return the gate's refusals.
fn refusals(path: &str, before: &str, after: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, before).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", WRITER]);
    let base = git(root, &["rev-parse", "HEAD"]);
    std::fs::write(&file, after).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "edit\n\nHand-Edit: edit"]);
    let gate = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/ci_commit_gate.py");
    let mut command = test_python::command();
    git_test_support::configure(&mut command, root);
    let output = command
        .current_dir(root)
        .env_remove("GITHUB_EVENT_PATH")
        .arg(gate)
        .args(["check", "--base", &base, "--head", "HEAD"])
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

#[test]
fn plain_hand_edit_has_no_diff_ceiling() {
    for (before, after) in [
        // parity-case: fifty
        (String::new(), "l\n".repeat(50)),
        // parity-case: fifty-one
        (String::new(), "l\n".repeat(51)),
        // parity-case: two-hundred
        (String::new(), "l\n".repeat(200)),
        // parity-case: rewrite
        ("l\n".repeat(60), "new\n".to_owned()),
        // A binary change, which has no line count.
        (String::new(), "\0\0".to_owned()),
    ] {
        let (passed, output) = refusals("docs/x.md", &before, &after);
        assert!(passed, "{output}");
    }
}

#[test]
fn hand_edit_still_refuses_protected_paths() {
    for path in ["src/plangraph/keeper/mcp.py", "roles.py", ".github/x.yml"] {
        let (passed, output) = refusals(path, "a\n", "b\n");
        assert!(!passed, "{output}");
        assert!(
            output.contains(&format!("hand-edit touches auth/door surface: {path}")),
            "{output}"
        );
    }
}
