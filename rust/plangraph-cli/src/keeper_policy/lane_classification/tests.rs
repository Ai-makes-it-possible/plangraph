//! Classify lane heads of real Git histories. Unmerged work comes first: a false close is the harm.
use super::*;
use pg_worker_core::git_test_support;
use std::{fs, path::Path};

const ITEM: &str = "demo:ITEM";

/// A repository whose commits carry increasing committer times.
pub(in crate::keeper_policy) struct Repo {
    pub(in crate::keeper_policy) root: tempfile::TempDir,
    clock: std::cell::Cell<u64>,
}

impl Repo {
    pub(in crate::keeper_policy) fn new() -> Self {
        let repo = Self {
            root: tempfile::tempdir().unwrap(),
            clock: std::cell::Cell::new(1_700_000_000),
        };
        repo.git(&["init", "-qb", "main"]);
        repo.write("base.txt", "base\n");
        repo.write("shared.txt", "v1\n");
        repo.commit("base");
        repo
    }

    pub(in crate::keeper_policy) fn path(&self) -> &Path {
        self.root.path()
    }

    pub(in crate::keeper_policy) fn git(&self, args: &[&str]) -> String {
        let time = format!("{} +0000", self.clock.get());
        let output = git_test_support::command(self.path())
            .args(args)
            .env("GIT_COMMITTER_DATE", &time)
            .env("GIT_AUTHOR_DATE", &time)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?} {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    pub(in crate::keeper_policy) fn write(&self, name: &str, body: &str) {
        fs::write(self.path().join(name), body).unwrap();
    }

    /// Commit everything one minute later than the previous commit and return its id.
    pub(in crate::keeper_policy) fn commit(&self, message: &str) -> String {
        self.clock.set(self.clock.get() + 60);
        self.git(&["add", "-A"]);
        self.git(&["commit", "--allow-empty", "-qm", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Start a lane at the current main commit.
    pub(in crate::keeper_policy) fn lane(&self, name: &str) {
        self.git(&["checkout", "-qb", name, "main"]);
    }

    pub(in crate::keeper_policy) fn main(&self) {
        self.git(&["checkout", "-q", "main"]);
    }

    fn class(&self, lane: &str) -> Class {
        let default = self.git(&["rev-parse", "main"]);
        let tip = self.git(&["rev-parse", lane]);
        classify(self.path(), &default, &tip, ITEM, true)
    }
}

/// One lane file that main never received keeps the whole lane open, next to an identical one.
#[test]
fn real_unmerged_work_stays_open() {
    let repo = Repo::new();
    repo.lane("lane/item");
    repo.write("shared.txt", "v2\n");
    repo.write("work.txt", "only on the lane\n");
    repo.commit("work");
    repo.main();
    repo.write("shared.txt", "v2\n");
    repo.commit("half\n\nPlan-Item: demo:ITEM");
    assert_eq!(repo.class("lane/item"), Class::Unmerged);
}

/// An older main commit of the same item never replaces newer lane work.
#[test]
fn newer_lane_work_is_not_superseded_by_an_older_item_commit() {
    let repo = Repo::new();
    repo.git(&["branch", "start"]);
    repo.write("shared.txt", "first delivery\n");
    repo.commit("first\n\nPlan-Item: demo:ITEM");
    repo.git(&["checkout", "-qb", "lane/item", "start"]);
    repo.write("shared.txt", "second delivery, not landed\n");
    repo.commit("second");
    assert_eq!(repo.class("lane/item"), Class::Unmerged);
}

/// A later change by another item, by nobody, or by a revert is no replacement.
#[test]
fn later_commits_of_others_and_reverts_do_not_supersede() {
    for message in [
        "other\n\nPlan-Item: demo:OTHER",
        "untagged",
        "Revert \"first\"\n\nPlan-Item: demo:ITEM",
        "revert the allowlist entries\n\nPlan-Item: demo:ITEM",
        "Train 9: drop b33 (revert merge 0123abc)\n\nPlan-Item: demo:ITEM",
        "train 2: drop\n\nPlan-Item: demo:ITEM",
        "back out\n\nTHIS REVERTS COMMIT 0123abc.\n\nPlan-Item: demo:ITEM",
        "part\n\nPlan-Item-Part: demo:ITEM",
    ] {
        let repo = Repo::new();
        repo.lane("lane/item");
        repo.write("shared.txt", "lane\n");
        repo.commit("work");
        repo.main();
        repo.write("shared.txt", "main\n");
        repo.commit(message);
        assert_eq!(repo.class("lane/item"), Class::Unmerged, "{message}");
    }
}

/// The item's replacement undone by an untagged commit is open again.
#[test]
fn an_unattributed_reversal_after_the_replacement_stays_open() {
    let repo = Repo::new();
    repo.lane("lane/item");
    repo.write("shared.txt", "lane\n");
    repo.commit("work");
    repo.main();
    repo.write("shared.txt", "final\n");
    repo.commit("replace\n\nPlan-Item: demo:ITEM");
    repo.write("shared.txt", "v1\n");
    repo.commit("back to the old text");
    assert_eq!(repo.class("lane/item"), Class::Unmerged);
}

/// An ancestor is merged; a squash with the same bytes, modes and removals is identical.
#[test]
fn ancestor_and_byte_identical_lanes_are_finished() {
    let repo = Repo::new();
    repo.git(&["branch", "lane/old"]);
    repo.lane("lane/item");
    repo.write("shared.txt", "v2\n");
    fs::remove_file(repo.path().join("base.txt")).unwrap();
    repo.write("renamed.txt", "base\n");
    repo.commit("work");
    repo.main();
    repo.write("shared.txt", "v2\n");
    fs::remove_file(repo.path().join("base.txt")).unwrap();
    repo.write("renamed.txt", "base\n");
    repo.commit("squash without a trailer");
    repo.write("elsewhere.txt", "later\n");
    repo.commit("unrelated");
    assert_eq!(repo.class("lane/old"), Class::Merged);
    assert_eq!(repo.class("lane/item"), Class::Identical);
}

/// A later commit of the same item replaces an earlier revision, deletions included.
#[test]
fn a_later_commit_of_the_same_item_supersedes_an_earlier_revision() {
    let repo = Repo::new();
    repo.lane("lane/item");
    repo.write("shared.txt", "draft\n");
    repo.write("base.txt", "draft too\n");
    repo.commit("draft");
    repo.main();
    repo.lane("lane/item-final");
    repo.write("shared.txt", "final\n");
    fs::remove_file(repo.path().join("base.txt")).unwrap();
    repo.commit("final\n\nPlan-Item: demo:ITEM");
    repo.main();
    repo.git(&[
        "merge",
        "-q",
        "--no-ff",
        "lane/item-final",
        "-m",
        "Merge pull request",
    ]);
    assert_eq!(repo.class("lane/item"), Class::SameItem);
    assert_eq!(repo.class("lane/item-final"), Class::Merged);
}

/// A head that is not in the repository, or content that may not be read, is unknown.
#[test]
fn a_missing_head_or_a_frozen_read_without_proof_is_unknown() {
    let repo = Repo::new();
    repo.lane("lane/item");
    repo.write("work.txt", "work\n");
    let tip = repo.commit("work");
    repo.main();
    let default = repo.git(&["rev-parse", "main"]);
    let absent = "1".repeat(40);
    assert_eq!(
        classify(repo.path(), &default, &absent, ITEM, true),
        Class::Unknown
    );
    assert_eq!(
        classify(repo.path(), &default, &tip, ITEM, false),
        Class::Unknown
    );
    assert_eq!(
        classify(repo.path(), &default, &tip, ITEM, true),
        Class::Unmerged
    );
    assert_eq!(
        classify(repo.path(), &default, &tip, ITEM, false),
        Class::Unmerged
    );
}

/// An untagged merge that brings the item's older version back over a later change is no proof.
#[test]
fn a_merge_that_restores_an_older_version_stays_open() {
    let repo = Repo::new();
    repo.lane("lane/item");
    repo.write("shared.txt", "lane\n");
    repo.commit("work");
    repo.main();
    repo.write("shared.txt", "final\n");
    repo.commit("replace\n\nPlan-Item: demo:ITEM");
    repo.lane("side");
    repo.write("side.txt", "side\n");
    repo.commit("side");
    repo.main();
    repo.write("shared.txt", "changed afterwards\n");
    repo.commit("untagged change");
    repo.git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
    repo.git(&["checkout", "side", "--", "shared.txt"]);
    repo.commit("Merge side");
    assert_eq!(repo.class("lane/item"), Class::Unmerged);
}

/// A merge that only carries the item's side into main keeps the item's commit as the proof.
#[test]
fn a_merge_that_takes_the_item_side_keeps_the_proof() {
    let repo = Repo::new();
    repo.lane("lane/item");
    repo.write("shared.txt", "lane\n");
    repo.commit("work");
    repo.main();
    repo.lane("delivery");
    repo.write("shared.txt", "final\n");
    repo.commit("replace\n\nPlan-Item: demo:ITEM");
    repo.main();
    repo.write("unrelated.txt", "other\n");
    repo.commit("unrelated");
    repo.git(&["merge", "-q", "--no-ff", "delivery", "-m", "Merge delivery"]);
    assert_eq!(repo.class("lane/item"), Class::SameItem);
}

/// Changes inside a directory that took the file's place say nothing about the file.
#[test]
fn a_directory_in_place_of_a_file_is_not_replaced_by_its_children() {
    let repo = Repo::new();
    repo.lane("lane/item");
    repo.write("shared.txt", "lane\n");
    repo.commit("work");
    repo.main();
    fs::remove_file(repo.path().join("shared.txt")).unwrap();
    fs::create_dir(repo.path().join("shared.txt")).unwrap();
    repo.write("shared.txt/child", "one\n");
    repo.commit("turn the file into a directory");
    repo.write("shared.txt/child", "two\n");
    repo.commit("edit below\n\nPlan-Item: demo:ITEM");
    assert_eq!(repo.class("lane/item"), Class::Unmerged);
}

/// More differing paths than are proven one by one leave the lane unknown.
#[test]
fn too_many_differing_paths_are_unknown() {
    let repo = Repo::new();
    repo.lane("lane/item");
    for number in 0..=PATH_LIMIT {
        repo.write(&format!("work-{number}.txt"), "work\n");
    }
    repo.commit("work");
    assert_eq!(repo.class("lane/item"), Class::Unknown);
}

/// A stored proof is no answer once the repository can no longer be judged.
#[test]
fn a_stored_proof_does_not_outlive_a_shallow_repository() {
    let repo = Repo::new();
    repo.lane("lane/item");
    repo.write("shared.txt", "v2\n");
    repo.commit("work");
    repo.main();
    repo.write("shared.txt", "v2\n");
    repo.commit("squash");
    assert_eq!(repo.class("lane/item"), Class::Identical);
    let base = repo.git(&["rev-list", "--max-parents=0", "main"]);
    repo.write(".git/shallow", &format!("{base}\n"));
    assert_eq!(repo.class("lane/item"), Class::Unknown);
}

/// The default side may change far more than one bounded read could list.
#[test]
fn a_large_default_side_does_not_hide_a_replacement() {
    let repo = Repo::new();
    repo.lane("lane/item");
    repo.write("shared.txt", "lane\n");
    repo.commit("work");
    repo.main();
    let filler = "x".repeat(200);
    for number in 0..6000 {
        repo.write(&format!("{filler}{number}"), "\n");
    }
    repo.commit("much unrelated work");
    repo.write("shared.txt", "final\n");
    repo.commit("final\n\nPlan-Item: demo:ITEM");
    assert_eq!(repo.class("lane/item"), Class::SameItem);
}

/// An octopus merge that only takes the one side which changed a path is followed into that side.
#[test]
fn an_octopus_merge_of_one_supplying_side_keeps_the_proof() {
    let repo = Repo::new();
    repo.lane("lane/item");
    repo.write("shared.txt", "lane\n");
    repo.commit("work");
    repo.main();
    repo.lane("side");
    repo.write("side.txt", "side\n");
    repo.commit("side");
    repo.main();
    repo.lane("final");
    repo.write("shared.txt", "final\n");
    repo.commit("final\n\nPlan-Item: demo:ITEM");
    repo.main();
    repo.write("other.txt", "main\n");
    repo.commit("main moves on");
    repo.git(&["merge", "-q", "--no-ff", "side", "final", "-m", "octopus"]);
    assert_eq!(repo.class("lane/item"), Class::SameItem);
}
