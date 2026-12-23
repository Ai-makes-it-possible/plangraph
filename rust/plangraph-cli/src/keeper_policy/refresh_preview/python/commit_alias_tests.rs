//! Rehearse a history rewrite of a real repository and verify the old `commit+ci` row afterwards.
use super::{Object, Python, Source};
use crate::keeper_policy::refresh_preview::daemon::test_support;
use pg_worker_core::git_test_support;
use serde_json::{json, Value};
use std::{fs, path::Path};

fn interpreter(name: &str) -> Option<Python> {
    test_support::interpreter_for(module_path!(), name)
}

/// A repository whose commits carry increasing committer times.
struct Repo {
    root: tempfile::TempDir,
    clock: std::cell::Cell<u64>,
}

impl Repo {
    fn new() -> Self {
        let repo = Self {
            root: tempfile::tempdir().unwrap(),
            clock: std::cell::Cell::new(1_700_000_000),
        };
        repo.git(&["init", "-qb", "main"]);
        repo.write("base.txt", "base\n");
        repo.commit("base");
        repo
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn git(&self, args: &[&str]) -> String {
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

    fn write(&self, name: &str, body: &str) {
        fs::write(self.path().join(name), body).unwrap();
    }

    /// Commit everything one minute later than the previous commit and return its id.
    fn commit(&self, message: &str) -> String {
        self.clock.set(self.clock.get() + 60);
        self.git(&["add", "-A"]);
        self.git(&["commit", "--allow-empty", "-qm", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn main(&self) {
        self.git(&["checkout", "-q", "main"]);
    }
}

/// The commit ids of one history: the release floor, the item's commit and its merge.
struct History {
    floor: String,
    work: String,
    merge: String,
}

/// Commit the floor, the item's lane and its merge on the current branch.
fn history(repo: &Repo, base: &str) -> History {
    repo.write("base.txt", base);
    let floor = repo.commit("release");
    repo.git(&["checkout", "-qb", "lane/item"]);
    repo.write("item.txt", "work\n");
    let work = repo.commit("work\n\nPlan-Item: demo:ITEM");
    repo.main();
    repo.git(&["merge", "-q", "--no-ff", "-m", "merge", "lane/item"]);
    let merge = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["branch", "-qD", "lane/item"]);
    History { floor, work, merge }
}

/// Land the item, then rewrite main and drop every object of the old history.
fn rewritten() -> (Repo, History, History) {
    let repo = Repo::new();
    let start = repo.git(&["rev-parse", "HEAD"]);
    let old = history(&repo, "private\n");
    repo.git(&["reset", "-q", "--hard", &start]);
    let new = history(&repo, "public\n");
    repo.git(&["reflog", "expire", "--expire=all", "--all"]);
    repo.git(&["update-ref", "-d", "ORIG_HEAD"]);
    repo.git(&["gc", "-q", "--prune=now"]);
    (repo, old, new)
}

/// A merge id the forge cannot answer for; it sorts before every other original.
const UNANSWERED: &str = "0000000000000000000000000000000000000001";

/// A forge that knows only the ids from before the rewrite; CI concludes as given.
fn forge(repo: &Repo, old: &History, conclusion: &str) -> String {
    let path = repo.path().join(".git/fake-gh");
    let run = json!({"total_count": 1, "check_runs": [{"id": 1, "name": "ci",
        "head_sha": old.work, "status": "completed", "conclusion": conclusion}]});
    let pulls = json!([{"number": 7, "merged_at": "2026-01-01T00:00:00Z",
        "merge_commit_sha": old.merge,
        "base": {"ref": "main", "repo": {"full_name": "owner/repo"}}}]);
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n*commits/{}/check-runs*) echo '{run}';;\n\
             *commits/{}/pulls*) echo '{pulls}';;\n*commits/{UNANSWERED}/pulls*) exit 1;;\n\
             *commits/*/pulls*) echo '[]';;\n\
             *) exit 1;;\nesac\n",
        old.work, old.merge
    );
    pg_worker_core::executable_test_support::write_private_executable(&path, script);
    path.to_str().unwrap().to_owned()
}

/// Run Keeper's own `commit+ci` verifier on a row recorded before the rewrite.
fn verify(py: &Python, repo: &Repo, gh: &str, commit: &str, floor: &str) -> (bool, String) {
    let floor = py.text(floor).unwrap();
    let reference = json!({"commit": commit});
    run(
        py,
        repo,
        gh,
        "commit+ci",
        reference,
        ("bind_floor_sha", &floor),
    )
}

/// Run one of Keeper's commit verifiers with one bound context value.
fn run(
    py: &Python,
    repo: &Repo,
    gh: &str,
    kind: &str,
    reference: Value,
    bound: (&str, &Object<'_>),
) -> (bool, String) {
    let git = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .method(
            "GitAdapter",
            &[&py.json(&json!({"demo": repo.path()})).unwrap()],
        )
        .unwrap();
    let ci = py
        .module("plangraph.keeper.evidence_ci")
        .unwrap()
        .attr("CIAdapter")
        .unwrap()
        .call(
            &[&py.json(&json!({"demo": "owner/repo"})).unwrap()],
            &[("gh", &py.text(gh).unwrap())],
        )
        .unwrap();
    let ctx = py
        .module("plangraph.keeper.evidence_types")
        .unwrap()
        .attr("Context")
        .unwrap()
        .call(&[], &[("git", &git), ("ci", &ci), bound])
        .unwrap();
    let item = py
        .json(&json!({"project": "demo", "key": "demo:ITEM"}))
        .unwrap();
    let evidence = py.json(&reference).unwrap();
    let result = py
        .module("plangraph.keeper.evidence")
        .unwrap()
        .method("verify", &[&py.text(kind).unwrap(), &item, &evidence, &ctx])
        .unwrap();
    let recorded: Value = result.attr("ref").unwrap().decode_json().unwrap();
    assert_eq!(recorded, reference, "the row is not rewritten");
    (
        result.attr("ok").unwrap().truth().unwrap(),
        result.attr("detail").unwrap().decode_json().unwrap(),
    )
}

fn pairs(old: &History, new: &History) -> Source {
    Source::Pairs(vec![
        (old.floor.clone(), new.floor.clone()),
        (old.work.clone(), new.work.clone()),
        (old.merge.clone(), new.merge.clone()),
    ])
}

/// The old row, floor and merged PR resolve; CI is asked about the recorded commit only.
#[test]
fn a_row_recorded_before_a_rewrite_verifies_through_the_map() {
    let Some(py) = interpreter("a_row_recorded_before_a_rewrite_verifies_through_the_map") else {
        return;
    };
    let (repo, old, new) = rewritten();
    let gh = forge(&repo, &old, "success");
    let without = verify(&py, &repo, &gh, &old.work, &old.floor);
    assert!(
        !without.0 && without.1.contains("does not exist"),
        "{without:?}"
    );

    py.install_commit_aliases(pairs(&old, &new)).unwrap();
    let (ok, detail) = verify(&py, &repo, &gh, &old.work, &old.floor);
    assert!(ok, "{detail}");
    assert!(detail.contains(&old.work), "{detail}");
}

/// The map only translates names: CI, the floor, removal and unknown commits still refuse.
#[test]
fn a_mapped_commit_still_needs_every_check() {
    let Some(py) = interpreter("a_mapped_commit_still_needs_every_check") else {
        return;
    };
    let (repo, old, new) = rewritten();
    py.install_commit_aliases(pairs(&old, &new)).unwrap();

    let red = forge(&repo, &old, "failure");
    let (ok, detail) = verify(&py, &repo, &red, &old.work, &old.floor);
    assert!(!ok && detail.starts_with("CI "), "{detail}");

    let green = forge(&repo, &old, "success");
    let (ok, detail) = verify(&py, &repo, &green, &old.work, &new.merge);
    assert!(!ok && detail.contains("does not descend"), "{detail}");

    let unknown = "1".repeat(40);
    let (ok, detail) = verify(&py, &repo, &green, &unknown, &old.floor);
    assert!(!ok && detail.contains("does not exist"), "{detail}");

    py.install_commit_aliases(Source::Pairs(vec![(old.work.clone(), "0".repeat(40))]))
        .unwrap();
    let (ok, detail) = verify(&py, &repo, &green, &old.work, &old.floor);
    assert!(
        !ok && detail.contains("removed by the history rewrite"),
        "{detail}"
    );
}

/// A map that cannot be read never turns a refusal into anything else.
#[test]
fn an_unreadable_map_keeps_the_refusal() {
    let Some(py) = interpreter("an_unreadable_map_keeps_the_refusal") else {
        return;
    };
    let (repo, old, _new) = rewritten();
    let gh = forge(&repo, &old, "success");
    py.install_commit_aliases(Source::Broken).unwrap();
    let (ok, detail) = verify(&py, &repo, &gh, &old.work, &old.floor);
    assert!(
        !ok && detail.contains("does not exist") && detail.contains("commit map unavailable"),
        "{detail}"
    );
}

/// A checkout that still holds the old history does not bring a removed commit back.
#[test]
fn a_removed_commit_is_refused_although_the_checkout_still_holds_it() {
    let Some(py) = interpreter("a_removed_commit_is_refused_although_the_checkout_still_holds_it")
    else {
        return;
    };
    let repo = Repo::new();
    let old = history(&repo, "private\n");
    let gh = forge(&repo, &old, "success");
    let (ok, detail) = verify(&py, &repo, &gh, &old.work, &old.floor);
    assert!(ok, "{detail}");

    let removed = vec![(old.work.clone(), "0".repeat(40))];
    py.install_commit_aliases(Source::Pairs(removed)).unwrap();
    let floor = py.text(&old.floor).unwrap();
    for kind in ["commit+ci", "commit"] {
        let bound = ("bind_floor_sha", &floor);
        let reference = json!({"commit": old.work});
        let (ok, detail) = run(&py, &repo, &gh, kind, reference, bound);
        assert!(
            !ok && detail.contains("removed by the history rewrite"),
            "{kind}: {detail}"
        );
    }
    // An empty `sha` does not hide the commit that the legacy verifier goes on to read.
    let bound = ("bind_floor_sha", &floor);
    let reference = json!({"sha": "", "commit": old.work});
    let (ok, detail) = run(&py, &repo, &gh, "commit", reference, bound);
    assert!(
        !ok && detail.contains("removed by the history rewrite"),
        "{detail}"
    );
    py.install_commit_aliases(Source::Broken).unwrap();
    let (ok, detail) = verify(&py, &repo, &gh, &old.work, &old.floor);
    assert!(!ok && detail.contains("commit map unavailable"), "{detail}");
}

/// Only the merge was rewritten: the map names no id of the row, and the row still resolves. A
/// forge that fails for another former id of the merge does not end the search.
#[test]
fn a_map_of_the_merge_alone_still_finds_the_pull_request() {
    let Some(py) = interpreter("a_map_of_the_merge_alone_still_finds_the_pull_request") else {
        return;
    };
    let repo = Repo::new();
    let old = history(&repo, "private\n");
    repo.git(&["commit", "-q", "--amend", "-m", "merge, reworded"]);
    let merge = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["reflog", "expire", "--expire=all", "--all"]);
    repo.git(&["update-ref", "-d", "ORIG_HEAD"]);
    repo.git(&["gc", "-q", "--prune=now"]);
    let gh = forge(&repo, &old, "success");
    let (ok, detail) = verify(&py, &repo, &gh, &old.work, &old.floor);
    assert!(!ok, "{detail}");

    py.install_commit_aliases(Source::Pairs(vec![
        (UNANSWERED.into(), merge.clone()),
        (old.merge.clone(), merge),
    ]))
    .unwrap();
    let (ok, detail) = verify(&py, &repo, &gh, &old.work, &old.floor);
    assert!(ok, "{detail}");
}

/// The legacy `commit` row reads the map too, and a damaged floor map is the verifier's to judge.
#[test]
fn a_legacy_row_and_a_damaged_floor_are_checked_through_the_map() {
    let Some(py) = interpreter("a_legacy_row_and_a_damaged_floor_are_checked_through_the_map")
    else {
        return;
    };
    let (repo, old, new) = rewritten();
    let gh = forge(&repo, &old, "success");
    py.install_commit_aliases(pairs(&old, &new)).unwrap();
    let floor = py.text(&old.floor).unwrap();
    let bound = ("bind_floor_sha", &floor);
    let reference = json!({"commit": old.work});
    let (ok, detail) = run(&py, &repo, &gh, "commit", reference, bound);
    assert!(ok, "{detail}");
    let damaged = py
        .module("builtins")
        .unwrap()
        .method("object", &[])
        .unwrap();
    let bound = ("bind_floor_shas", &damaged);
    // Whatever Keeper decides about such a row, it answers with a result.
    let reference = json!({"commit": old.work});
    run(&py, &repo, &gh, "commit+ci", reference, bound);
}
