use super::*;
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
            ("meta", "REQUEST_CHANGES"),
        ],
    );
    let families = approval_families(&text, "abc").unwrap();
    assert_eq!(
        families.into_iter().collect::<Vec<_>>(),
        ["google", "moonshot"]
    );
    assert_eq!(approval_families(&text, "other"), None);
}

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
    let (root, base, _) = repo();
    let error = check(root.path(), "HEAD", &base, 2, 300).unwrap_err();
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
    let error = check(root.path(), &reviewed, &base, 2, 300).unwrap_err();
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
    let error = check(root.path(), &head, &base, 2, 300).unwrap_err();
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
    let pass = check(root.path(), "HEAD", &main, 2, 300).unwrap();
    assert_eq!((pass.reviewed, pass.fix_lines), (reviewed, 0));
}

#[test]
fn an_approval_whose_base_the_reviewed_head_lacks_is_refused() {
    let (root, base, reviewed) = repo();
    write_approval(
        root.path(),
        &reviewed,
        &reviewed,
        &[("google", "PASS"), ("meta", "PASS")],
    );
    let _ = base;
    let error = check(root.path(), &reviewed, "main", 2, 300);
    assert!(
        error.is_ok(),
        "the reviewed head contains itself: {error:?}"
    );
    write_approval(
        root.path(),
        "0000000000000000000000000000000000000000",
        &reviewed,
        &[("google", "PASS"), ("meta", "PASS")],
    );
    let error = check(root.path(), &reviewed, "main", 2, 300).unwrap_err();
    assert!(error.contains("approval names no base"), "{error}");
}
