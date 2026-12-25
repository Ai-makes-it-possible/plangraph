use super::*;
use crate::review_join::approval_families;
use std::path::Path;

fn sh(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(repo: &Path, file: &str, lines: usize) -> String {
    let body: String = (0..lines).map(|i| format!("line {i}\n")).collect();
    fs::write(repo.join(file), body).unwrap();
    sh(repo, &["add", file]);
    sh(repo, &["commit", "-q", "-m", file]);
    sh(repo, &["rev-parse", "HEAD"])
}

fn approval(base: &str, head: &str, seats: &[(&str, &str)]) -> String {
    let mut text = format!("ITEM: none\nBASE: {base}\nWRITER_FAMILIES: openai\n");
    for (family, verdict) in seats {
        text.push_str(&format!(
            "SEAT 1/1 run=run-x status=completed exit=0 leg=l family={family} verdict={verdict} test_gaming=NONE harness=h files_read=None paths=all\n"
        ));
    }
    text.push_str(&format!("HEAD: {head}\nVERDICT: PASS\n"));
    text
}

fn write_approval(repo: &Path, base: &str, head: &str, seats: &[(&str, &str)]) {
    let dir = repo.join(".git/reviews");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("approval-{head}.txt")),
        approval(base, head, seats),
    )
    .unwrap();
}

fn repo() -> (tempfile::TempDir, String, String) {
    let root = tempfile::tempdir().unwrap();
    sh(root.path(), &["init", "-q", "-b", "main"]);
    let base = commit(root.path(), "base.txt", 3);
    sh(root.path(), &["checkout", "-q", "-b", "beta"]);
    let reviewed = commit(root.path(), "work.txt", 500);
    (root, base, reviewed)
}

#[test]
fn approval_families_count_passing_non_writer_families_of_that_head() {
    let text = approval(
        "base",
        "abc",
        &[
            ("google", "PASS"),
            ("moonshot", "PASS"),
            ("openai", "PASS"),
            ("", "PASS"),
            ("meta", "REQUEST_CHANGES"),
        ],
    );
    let path = Path::new("approval-abc.txt");
    let families = approval_families(path, &text, "base", "abc").unwrap();
    assert_eq!(
        families.into_iter().collect::<Vec<_>>(),
        ["google", "moonshot"]
    );
    assert!(approval_families(path, &text, "base", "other").is_err());
}

#[path = "review_gate_join_tests.rs"]
mod joined;
#[cfg(all(test, unix))]
pub(crate) use joined::publish_split;

#[test]
fn reviewed_head_with_two_families_and_a_small_fix_tail_passes() {
    let (root, base, reviewed) = repo();
    write_approval(
        root.path(),
        &base,
        &reviewed,
        &[("google", "PASS"), ("moonshot", "PASS")],
    );
    let head = commit(root.path(), "fix.txt", 10);
    let pass = check(root.path(), &head, &base, 2, 300).unwrap();
    assert_eq!(pass.reviewed, reviewed);
    assert_eq!(pass.fix_lines, 10);
}

#[test]
fn unreviewed_head_is_refused() {
    let (root, base, head) = repo();
    let error = check(root.path(), &head, &base, 2, 300)
        .unwrap_err()
        .to_string();
    assert!(error.contains("no passing review approval"), "{error}");
}

#[test]
fn one_reviewer_family_is_refused_when_two_are_required() {
    let (root, base, reviewed) = repo();
    write_approval(
        root.path(),
        &base,
        &reviewed,
        &[("google", "PASS"), ("openai", "PASS")],
    );
    let error = check(root.path(), &reviewed, &base, 2, 300)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("1 reviewer families (google), 2 required"),
        "{error}"
    );
    assert!(check(root.path(), &reviewed, &base, 1, 300).is_ok());
}

#[test]
fn a_large_tail_after_the_review_is_refused() {
    let (root, base, reviewed) = repo();
    write_approval(
        root.path(),
        &base,
        &reviewed,
        &[("google", "PASS"), ("meta", "PASS")],
    );
    let head = commit(root.path(), "more.txt", 400);
    let error = check(root.path(), &head, &base, 2, 300)
        .unwrap_err()
        .to_string();
    assert!(error.contains("fix tail of 400 changed lines"), "{error}");
}

#[test]
fn a_merge_of_the_current_base_after_the_review_is_not_fix_tail() {
    let (root, base, reviewed) = repo();
    write_approval(
        root.path(),
        &base,
        &reviewed,
        &[("google", "PASS"), ("meta", "PASS")],
    );
    sh(root.path(), &["checkout", "-q", "main"]);
    let main = commit(root.path(), "hotfix.txt", 600);
    sh(root.path(), &["checkout", "-q", "beta"]);
    sh(root.path(), &["merge", "-q", "--no-edit", "main"]);
    let head = sh(root.path(), &["rev-parse", "HEAD"]);
    let pass = check(root.path(), &head, &main, 2, 300).unwrap();
    assert_eq!((pass.reviewed, pass.fix_lines), (reviewed, 0));
}

#[test]
fn an_approval_whose_base_the_reviewed_head_lacks_is_refused() {
    let (root, _, reviewed) = repo();
    write_approval(
        root.path(),
        &reviewed,
        &reviewed,
        &[("google", "PASS"), ("meta", "PASS")],
    );
    assert!(check(root.path(), &reviewed, "main", 2, 300).is_err());
    write_approval(
        root.path(),
        "0000000000000000000000000000000000000000",
        &reviewed,
        &[("google", "PASS"), ("meta", "PASS")],
    );
    let error = check(root.path(), &reviewed, "main", 2, 300)
        .unwrap_err()
        .to_string();
    assert!(error.contains("approval names no base"), "{error}");
}

#[test]
fn a_partial_review_based_on_topic_work_is_refused() {
    let (root, base, first) = repo();
    let reviewed = commit(root.path(), "second.txt", 10);
    let seats = [("google", "PASS"), ("meta", "PASS")];
    write_approval(root.path(), &first, &reviewed, &seats);
    assert!(check(root.path(), &reviewed, &base, 2, 300).is_err());
    write_approval(root.path(), &base, &reviewed, &seats);
    assert!(check(root.path(), &reviewed, &base, 2, 300).is_ok());
}

#[test]
fn whole_range_review_uses_the_current_base_fork() {
    let (root, old_base, _) = repo();
    let path = root.path();
    sh(path, &["checkout", "-q", "main"]);
    commit(path, "upstream.txt", 2);
    sh(path, &["checkout", "-q", "beta"]);
    sh(path, &["merge", "-q", "--no-edit", "main"]);
    let reviewed = sh(path, &["rev-parse", "HEAD"]);
    sh(path, &["checkout", "-q", "main"]);
    let main = commit(path, "later.txt", 2);
    let seats = [("google", "PASS"), ("meta", "PASS")];
    write_approval(path, &old_base, &reviewed, &seats);
    assert!(check(path, &reviewed, &main, 2, 300).is_err());
    write_approval(path, &main, &reviewed, &seats);
    assert!(check(path, &reviewed, &main, 2, 300).is_ok());
}

#[test]
fn approval_without_writer_attribution_is_refused() {
    let (root, base, reviewed) = repo();
    let seats = [("openai", "PASS"), ("meta", "PASS")];
    let dir = root.path().join(".git/reviews");
    fs::create_dir_all(&dir).unwrap();
    for replacement in ["", "WRITER_FAMILIES: , \n"] {
        let body =
            approval(&base, &reviewed, &seats).replace("WRITER_FAMILIES: openai\n", replacement);
        fs::write(dir.join(format!("approval-{reviewed}.txt")), body).unwrap();
        assert!(check(root.path(), &reviewed, &base, 2, 300).is_err());
    }
}

#[test]
fn merge_resolution_is_counted_against_the_fix_limit() {
    let (root, base, reviewed) = repo();
    let path = root.path();
    write_approval(
        path,
        &base,
        &reviewed,
        &[("google", "PASS"), ("meta", "PASS")],
    );
    sh(path, &["checkout", "-q", "main"]);
    let main = commit(path, "work.txt", 1);
    sh(path, &["checkout", "-q", "beta"]);
    let merge = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["merge", "--no-commit", "main"])
        .output()
        .unwrap();
    assert_eq!(merge.status.code(), Some(1));
    assert!(!sh(path, &["ls-files", "-u"]).is_empty());
    let head = commit(path, "work.txt", 900);
    let error = check(path, &head, &main, 2, 300).unwrap_err().to_string();
    assert!(error.contains("fix tail of"), "{error}");
    assert!(check(path, &head, &main, 2, 2000).is_ok());
}

#[test]
fn binary_and_submodule_fix_tail_changes_are_refused() {
    for binary in [true, false] {
        let (root, base, reviewed) = repo();
        let path = root.path();
        write_approval(
            path,
            &base,
            &reviewed,
            &[("google", "PASS"), ("meta", "PASS")],
        );
        if binary {
            fs::write(path.join("asset.bin"), vec![0; 4096]).unwrap();
            sh(path, &["add", "asset.bin"]);
        } else {
            sh(
                path,
                &[
                    "update-index",
                    "--add",
                    "--cacheinfo",
                    &format!("160000,{base},link"),
                ],
            );
        }
        sh(path, &["commit", "-q", "-m", "fix"]);
        let head = sh(path, &["rev-parse", "HEAD"]);
        let error = check(path, &head, &base, 2, 300).unwrap_err();
        let reason = if binary { "binary" } else { "submodule" };
        assert!(
            matches!(error, GateError::Refused(ref message) if message.contains(reason)),
            "{error}"
        );
    }
}

#[test]
fn invalid_git_revisions_exit_two_and_missing_approval_exits_one() {
    let (root, _, _) = repo();
    for (head, base, expected) in [("bad", "main", 2), ("HEAD", "bad", 2), ("HEAD", "main", 1)] {
        let args = [
            "--repo",
            root.path().to_str().unwrap(),
            "--head",
            head,
            "--base",
            base,
        ];
        assert_eq!(run(&args.map(str::to_owned)), expected);
    }
}
