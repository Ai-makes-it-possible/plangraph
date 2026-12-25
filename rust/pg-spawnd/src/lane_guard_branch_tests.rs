use crate::lane_launch::check_writer_lanes;
use pg_worker_core::git_test_support::{command, main_checkout};
use std::path::Path;

/// Run one git command in the fixture checkout and return its trimmed output.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = command(repo).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A commit that `origin/main` does not contain.
fn unmerged(repo: &Path) -> String {
    git(
        repo,
        &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "side"],
    )
}

/// Publish a remote-tracking ref at a commit that is not merged.
fn remote_branch(repo: &Path, name: &str) -> String {
    let commit = unmerged(repo);
    git(
        repo,
        &["update-ref", &format!("refs/remotes/{name}"), &commit],
    );
    commit
}

/// The refusal of one fleet-shaped launch of `key` in `repo`, or `None` when it is admitted.
fn refusal(repo: &Path, key: &str, reason: Option<&str>) -> Option<String> {
    let state = tempfile::tempdir().unwrap();
    let keys = [key.to_owned()];
    check_writer_lanes(state.path(), Some(repo), None, &keys, reason, |_, _, _| {
        Ok(false)
    })
    .err()
    .map(|refusal| {
        assert_eq!(refusal.code, "lane_collision", "{}", refusal.message);
        refusal.message
    })
}

#[test]
fn unmerged_remote_lane_branches_hold_the_key_slug() {
    let repo = main_checkout();
    let commit = remote_branch(repo.path(), "origin/lane/work-item-two");
    let text = refusal(repo.path(), "demo:WORK-ITEM", Some("asked to run twice")).unwrap();
    assert!(
        text.contains("demo:WORK-ITEM is held by live lane origin/lane/work-item-two (branch)"),
        "{text}"
    );
    assert!(text.contains("merge or delete"), "{text}");
    git(
        repo.path(),
        &["update-ref", "refs/remotes/origin/main", &commit],
    );
    assert_eq!(refusal(repo.path(), "demo:WORK-ITEM", None), None);
}

#[test]
fn branch_slug_matches_whole_tokens_only() {
    let repo = main_checkout();
    remote_branch(repo.path(), "origin/lane/fixture_work.item");
    for held in ["demo:FIXTURE", "demo:FIXTURE-WORK", "demo:work-item"] {
        assert!(refusal(repo.path(), held, None).is_some(), "{held}");
    }
    for free in [
        "demo:FIX",
        "demo:ITEM-WORK",
        "demo:FIXTURE-ITEM",
        "demo:WOR",
    ] {
        assert_eq!(refusal(repo.path(), free, None), None, "{free}");
    }
}

#[test]
fn the_remote_name_is_not_part_of_a_branch_slug() {
    let repo = main_checkout();
    remote_branch(repo.path(), "origin/lane/other");
    git(
        repo.path(),
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/lane/other",
        ],
    );
    assert_eq!(refusal(repo.path(), "demo:ORIGIN", None), None);
    assert_eq!(refusal(repo.path(), "demo:HEAD", None), None);
}

#[test]
fn a_branch_holds_a_key_with_a_second_colon_by_all_its_id_tokens() {
    let repo = main_checkout();
    remote_branch(repo.path(), "origin/lane/part-only");
    remote_branch(repo.path(), "origin/lane/second-only");
    assert_eq!(refusal(repo.path(), "demo:PART:SECOND", None), None);
    remote_branch(repo.path(), "upstream/part.second");
    assert!(refusal(repo.path(), "demo:PART:SECOND", None).is_some());
}

#[test]
fn the_own_branch_and_an_unlistable_repository_hold_nothing() {
    let repo = main_checkout();
    remote_branch(repo.path(), "origin/lane/own-item");
    assert!(refusal(repo.path(), "demo:OWN-ITEM", None).is_some());
    git(repo.path(), &["checkout", "-qb", "lane/own-item"]);
    assert_eq!(refusal(repo.path(), "demo:OWN-ITEM", None), None);
    let folder = tempfile::tempdir().unwrap();
    assert_eq!(refusal(folder.path(), "demo:OWN-ITEM", None), None);
}
