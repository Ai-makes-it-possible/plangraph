//! The TEST-DROP notice of a pull request against main.
use super::{git_command, write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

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
    select_to(root, base_ref, base, head, Stdio::piped())
}

/// The same call with its stderr sent to `stderr`.
fn select_to(
    root: &Path,
    base_ref: &str,
    base: &str,
    head: &str,
    stderr: Stdio,
) -> (Output, String) {
    let file = root.join(".git/selection.txt");
    std::fs::write(&file, "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root)
        .env_remove("GITHUB_SHA")
        .env_remove("GITHUB_STEP_SUMMARY")
        .env("GITHUB_OUTPUT", &file)
        .args(["ci", "select", "--event", "pull_request", "--labels", "[]"])
        .args(["--base-ref", base_ref, "--head-ref", "part"])
        .args(["--base", base, "--head", head])
        .stderr(stderr)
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
    commit(root, "main adds tests");
    git(root, &["checkout", "-q", "part"]);
    git(root, &["merge", "-q", "--no-ff", "--no-commit", "main"]);
    write(root, OTHER, &tests(&["also_main"]));
    let resolution = commit(root, "merge main and drop one of its tests");
    write(root, "src/later.txt", "later\n");
    let head = commit(root, "tip");
    // The event base moves on after that merge, so it is not the merge base.
    git(root, &["checkout", "-q", "main"]);
    write(root, "rust/demo/tests/late.rs", &tests(&["later_on_main"]));
    let base = commit(root, "main moves on");
    // The checkout is not the pull request head: its tree holds every test again.
    git(root, &["checkout", "-q", "--detach", &base]);
    write(root, SUITE, &tests(&["keep", "early"]));
    write(root, OTHER, &tests(&["from_main", "also_main"]));
    commit(root, "checkout of the run");
    assert_eq!(
        notices(root, &base, &head),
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

/// A merge that removes what its first parent held is named, not the side that deleted it first.
#[test]
fn select_names_the_merge_that_drops_a_first_parent_test() {
    let temp = repo();
    let root = temp.path();
    let base = git(root, &["rev-parse", "main"]);
    git(root, &["checkout", "-qb", "side"]);
    write(root, SUITE, &tests(&["keep"]));
    commit(root, "delete on a side branch");
    git(root, &["checkout", "-q", "part"]);
    write(root, "src/part.txt", "part\n");
    commit(root, "part keeps the test");
    git(
        root,
        &["merge", "-q", "--no-ff", "-m", "take the side", "side"],
    );
    let merge = git(root, &["rev-parse", "HEAD"]);
    assert_eq!(notices(root, &base, &merge), [line(SUITE, "early", &merge)]);
}

/// A merge that leaves out a side's restoration is named, not the earlier removal.
#[test]
fn select_names_the_merge_that_drops_a_restoration() {
    let temp = repo();
    let root = temp.path();
    let base = git(root, &["rev-parse", "main"]);
    write(root, SUITE, &tests(&["keep"]));
    commit(root, "delete");
    git(root, &["checkout", "-qb", "side"]);
    write(root, SUITE, &tests(&["keep", "early"]));
    commit(root, "restore on a side branch");
    git(root, &["checkout", "-q", "part"]);
    write(root, "src/part.txt", "part\n");
    commit(root, "part goes on");
    git(root, &["merge", "-q", "--no-ff", "--no-commit", "side"]);
    write(root, SUITE, &tests(&["keep"]));
    let merge = commit(root, "take the side without its restoration");
    assert_eq!(notices(root, &base, &merge), [line(SUITE, "early", &merge)]);
}

/// A side that brought the test back wins over a later removal on the side that did not.
#[test]
fn select_names_the_merge_that_drops_a_restoration_after_a_second_removal() {
    let temp = repo();
    let root = temp.path();
    let base = git(root, &["rev-parse", "main"]);
    write(root, SUITE, &tests(&["keep"]));
    commit(root, "delete, shared by both sides");
    git(root, &["checkout", "-qb", "side"]);
    write(root, SUITE, &tests(&["keep", "early"]));
    commit(root, "restore and keep");
    git(root, &["checkout", "-q", "part"]);
    write(root, SUITE, &tests(&["keep", "early"]));
    commit(root, "restore");
    write(root, SUITE, &tests(&["keep"]));
    commit(root, "delete again");
    git(root, &["merge", "-q", "--no-ff", "--no-commit", "side"]);
    write(root, SUITE, &tests(&["keep"]));
    let merge = commit(root, "take the side without its restoration");
    assert_eq!(notices(root, &base, &merge), [line(SUITE, "early", &merge)]);
}

/// A side that cannot have brought the test back is not read.
#[test]
fn select_does_not_read_a_side_that_restored_nothing() {
    let temp = repo();
    let root = temp.path();
    let base = git(root, &["rev-parse", "main"]);
    git(root, &["checkout", "-qb", "side"]);
    write(root, SUITE, "fn also broken(\n");
    commit(root, "an unreadable side");
    git(root, &["checkout", "-q", "part"]);
    write(root, SUITE, &tests(&["keep"]));
    let lost = commit(root, "delete");
    git(
        root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "--no-commit",
            "-s",
            "ours",
            "side",
        ],
    );
    let merge = commit(root, "merge the side, keep this tree");
    assert_eq!(notices(root, &base, &merge), [line(SUITE, "early", &lost)]);
}

/// A side with a history of its own restored nothing and hides no loss.
#[test]
fn select_names_the_removal_beside_an_unrelated_side() {
    let temp = repo();
    let root = temp.path();
    let base = git(root, &["rev-parse", "main"]);
    write(root, SUITE, &tests(&["keep"]));
    let lost = commit(root, "delete");
    git(root, &["checkout", "-q", "--orphan", "side"]);
    git(root, &["rm", "-rqf", "."]);
    write(root, "src/own.txt", "own\n");
    commit(root, "a history of its own");
    git(root, &["checkout", "-q", "part"]);
    git(
        root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "--allow-unrelated-histories",
            "-m",
            "take it",
            "side",
        ],
    );
    let merge = git(root, &["rev-parse", "HEAD"]);
    assert_eq!(notices(root, &base, &merge), [line(SUITE, "early", &lost)]);
}

/// A rename main made reaches the pull request by a merge and moves the identities with it.
#[test]
fn select_follows_a_rename_that_main_made() {
    let moved = "rust/demo/tests/moved.rs";
    for (part, lost) in [
        (&["keep", "early", "added"][..], None),
        (&["keep"][..], Some("early")),
    ] {
        let temp = repo();
        let root = temp.path();
        write(root, SUITE, &tests(part));
        let changed = commit(root, "change the suite under its old name");
        git(root, &["checkout", "-q", "main"]);
        git(root, &["mv", SUITE, moved]);
        let base = commit(root, "main renames the suite");
        git(root, &["checkout", "-q", "part"]);
        git(root, &["merge", "-q", "--no-ff", "-m", "take main", "main"]);
        let head = git(root, &["rev-parse", "HEAD"]);
        let expected: Vec<_> = lost
            .map(|name| line(moved, name, &changed))
            .into_iter()
            .collect();
        assert_eq!(notices(root, &base, &head), expected, "{part:?}");
    }
}

/// A test the head has at its merge-base path under its name is there, whatever file a rename
/// carried the old content to.
#[test]
fn select_keeps_a_test_back_at_its_merge_base_path() {
    let temp = repo();
    let root = temp.path();
    let base = git(root, &["rev-parse", "main"]);
    let moved = "rust/demo/tests/moved.rs";
    git(root, &["mv", SUITE, moved]);
    commit(root, "rename");
    // The old path comes back as it was, or as a new suite that holds one of the names.
    for back in [&["keep", "early"][..], &["early", "fresh"][..]] {
        write(root, SUITE, &tests(back));
        write(root, moved, &tests(&["keep"]));
        let head = commit(root, "the name is back at its path");
        assert!(notices(root, &base, &head).is_empty(), "{back:?}");
    }
}

/// A path a renamed file has left does not stand for that file any more.
#[test]
fn select_forgets_a_path_a_renamed_file_left() {
    let temp = repo();
    let root = temp.path();
    let base = git(root, &["rev-parse", "main"]);
    let between = "rust/demo/tests/between.rs";
    let last = "rust/demo/tests/last.rs";
    git(root, &["mv", SUITE, between]);
    commit(root, "rename");
    git(root, &["mv", between, last]);
    commit(root, "rename again");
    write(root, last, &tests(&["keep"]));
    write(root, between, &tests(&["early"]));
    let lost = commit(root, "lose it, same name at the path left behind");
    assert_eq!(notices(root, &base, &lost), [line(SUITE, "early", &lost)]);
}

/// A path is read as it is written, and its colons cannot pass for the name delimiter.
#[cfg(unix)]
#[test]
fn select_reads_colon_paths_literally_and_escapes_them() {
    let temp = repo();
    let root = temp.path();
    let odd = ":odd::suite.rs";
    git(root, &["checkout", "-q", "main"]);
    write(root, odd, &tests(&["stays", "goes"]));
    let base = commit(root, "a file whose name looks like a pathspec");
    git(root, &["checkout", "-qB", "part"]);
    write(root, odd, &tests(&["stays"]));
    let head = commit(root, "one loss");
    let shown = r"\:odd\:\:suite.rs";
    assert_eq!(notices(root, &base, &head), [line(shown, "goes", &head)]);
}

/// A notice that cannot be written does not stop the selection.
#[cfg(target_os = "linux")]
#[test]
fn select_survives_an_unwritable_stderr() {
    let temp = repo();
    let root = temp.path();
    let base = git(root, &["rev-parse", "main"]);
    write(root, SUITE, &tests(&["keep"]));
    let lost = commit(root, "one loss");
    write(root, SUITE, "fn also broken(\n");
    let unreadable = commit(root, "unreadable inventory");
    // A loss line and the unavailable line.
    for head in [lost, unreadable] {
        let full = std::fs::File::options()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let (output, file) = select_to(root, "main", &base, &head, full.into());
        assert!(output.status.success(), "{:?}", output.status);
        assert!(!file.is_empty());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), file);
    }
}

/// An unreadable comparison gives one notice and no failure.
#[test]
fn select_reports_one_unavailable_notice() {
    let temp = repo();
    let root = temp.path();
    git(root, &["checkout", "-q", "main"]);
    write(root, OTHER, &tests(&["stays", "goes"]));
    let base = commit(root, "a second suite");
    git(root, &["checkout", "-qB", "part"]);
    // The readable loss sorts before the unreadable file.
    write(root, OTHER, &tests(&["stays"]));
    let readable = commit(root, "one loss");
    assert_eq!(
        notices(root, &base, &readable),
        [line(OTHER, "goes", &readable)]
    );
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
