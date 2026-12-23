//! The TEST-DROP notice of a pull request against main.
use super::{git_command, write};
use std::path::Path;
use std::process::{Command, Output};

const SUITE: &str = "rust/demo/tests/suite.rs";
const OTHER: &str = "rust/demo/tests/other.rs";

/// One Rust source holding a test per name.
fn tests(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!("#[test]\nfn {name}() {{}}\n"))
        .collect()
}

/// Run one Git command in the fixture.
fn git(root: &Path, args: &[&str]) -> String {
    let output = git_command(root).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Commit everything and return the new revision.
fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "--allow-empty", "-qm", message]);
    git(root, &["rev-parse", "HEAD"])
}

/// A main branch with two tests in the suite and a part branch checked out from it.
fn repo() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q", "-b", "main"]);
    write(root, SUITE, &tests(&["keep", "early"]));
    commit(root, "base");
    git(root, &["checkout", "-qb", "part"]);
    temp
}

/// The workflow's selection call, its output and the workflow output file.
fn select(root: &Path, base_ref: &str, base: &str, head: &str) -> (Output, String) {
    let file = root.join(".git/selection.txt");
    std::fs::write(&file, "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root)
        .env_remove("GITHUB_SHA")
        .env("GITHUB_OUTPUT", &file)
        .args(["ci", "select", "--event", "pull_request", "--labels", "[]"])
        .args(["--base-ref", base_ref, "--head-ref", "part"])
        .args(["--base", base, "--head", head])
        .output()
        .unwrap();
    (output, std::fs::read_to_string(file).unwrap())
}

/// Run for a main PR and require the selection to succeed; return the notice lines.
fn notices(root: &Path, base: &str, head: &str) -> Vec<String> {
    let (output, file) = select(root, "main", base, head);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    assert_eq!(String::from_utf8(output.stdout).unwrap(), file);
    assert!(!file.contains("TEST-DROP"), "{file}");
    stderr
        .lines()
        .filter(|line| line.starts_with("TEST-DROP"))
        .map(str::to_owned)
        .collect()
}

/// The notice expected for one dropped test.
fn line(path: &str, name: &str, commit: &str) -> String {
    format!("TEST-DROP {path}::{name} dropped by {commit}")
}

/// A removed test is reported with its whole commit name.
#[test]
fn select_reports_full_removal_commit() {
    let temp = repo();
    let root = temp.path();
    write(root, SUITE, &tests(&["keep"]));
    let early = commit(root, "delete before the tip");
    git(root, &["checkout", "-q", "main"]);
    write(root, OTHER, &tests(&["from_main", "also_main"]));
    let main = commit(root, "main adds tests");
    git(root, &["checkout", "-q", "part"]);
    git(root, &["merge", "-q", "--no-ff", "--no-commit", "main"]);
    write(root, OTHER, &tests(&["also_main"]));
    let resolution = commit(root, "merge main and drop one of its tests");
    write(root, "src/later.txt", "later\n");
    let head = commit(root, "tip");
    // The checkout is the synthetic merge of the run, not the pull request head.
    let tree = git(root, &["rev-parse", "HEAD^{tree}"]);
    let synthetic = git(
        root,
        &["commit-tree", &tree, "-p", &main, "-p", &head, "-m", "run"],
    );
    git(root, &["checkout", "-q", "--detach", &synthetic]);
    assert_eq!(
        notices(root, &main, &head),
        [
            line(OTHER, "from_main", &resolution),
            line(SUITE, "early", &early),
        ]
    );
}

/// A test that is still there is no drop.
#[test]
fn select_omits_kept_renamed_and_restored_tests() {
    let temp = repo();
    let root = temp.path();
    let base = git(root, &["rev-parse", "main"]);
    let moved = "rust/demo/tests/moved.rs";
    write(root, "src/kept.txt", "change\n");
    let head = commit(root, "kept");
    assert!(notices(root, &base, &head).is_empty());
    git(root, &["mv", SUITE, moved]);
    let head = commit(root, "rename");
    assert!(notices(root, &base, &head).is_empty());
    git(root, &["mv", moved, SUITE]);
    let head = commit(root, "rename back");
    assert!(notices(root, &base, &head).is_empty());
    write(root, SUITE, &tests(&["keep"]));
    commit(root, "delete");
    write(root, SUITE, &tests(&["keep", "early"]));
    let head = commit(root, "restore");
    assert!(notices(root, &base, &head).is_empty());
    // A test of the same name in another file does not hide the loss.
    write(root, SUITE, &tests(&["keep"]));
    write(root, OTHER, &tests(&["early"]));
    let lost = commit(root, "lose it, same name elsewhere");
    assert_eq!(notices(root, &base, &lost), [line(SUITE, "early", &lost)]);
}

/// An unreadable comparison gives one notice and no failure.
#[test]
fn select_reports_one_unavailable_notice() {
    let temp = repo();
    let root = temp.path();
    let base = git(root, &["rev-parse", "main"]);
    write(root, SUITE, &tests(&["keep"]));
    commit(root, "one loss");
    write(root, SUITE, "fn also broken(\n");
    let head = commit(root, "unreadable inventory");
    let absent = "f".repeat(40);
    for base in [base.as_str(), absent.as_str()] {
        let lines = notices(root, base, &head);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("TEST-DROP unavailable"), "{lines:?}");
        let (scoped, scoped_file) = select(root, "main", base, &head);
        let (other, other_file) = select(root, "release", base, &head);
        assert_eq!(scoped.status.code(), other.status.code());
        assert_eq!(scoped_file, other_file);
        assert!(!String::from_utf8_lossy(&other.stderr).contains("TEST-DROP"));
    }
}

/// A reused full run still reports the drop.
#[cfg(unix)]
#[test]
fn reuse_full_reports_loss_after_valid_proof() {
    let suite = tests(&["keep", "early"]);
    let fixture = super::selection::Dispatch::new(&[(SUITE, &suite)], |root| {
        write(root, SUITE, &tests(&["keep"]));
    });
    let main_pr = [
        ("GITHUB_EVENT_NAME", "pull_request"),
        ("GITHUB_BASE_REF", "main"),
    ];
    let plain = fixture.reuse(&fixture.blob, &[]);
    let scoped = fixture.reuse(&fixture.blob, &main_pr);
    assert!(plain.status.success() && scoped.status.success());
    assert_eq!(plain.stdout, scoped.stdout);
    assert!(!String::from_utf8_lossy(&plain.stderr).contains("TEST-DROP"));
    let stderr = String::from_utf8_lossy(&scoped.stderr);
    let found: Vec<_> = stderr
        .lines()
        .filter(|found| found.starts_with("TEST-DROP"))
        .collect();
    assert_eq!(found, [line(SUITE, "early", &fixture.head)]);
    let rejected = fixture.reuse(&"0".repeat(40), &main_pr);
    assert!(!rejected.status.success());
    assert!(!String::from_utf8_lossy(&rejected.stderr).contains("TEST-DROP"));
}
