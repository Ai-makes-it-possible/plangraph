#![cfg(unix)]

use pg_hook::script_gate::register::{landing_count, Kind, Mutation, Snapshot};
use std::{path::Path, process::Command};

/// Make fixture commits without touching Git configuration or running hooks.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Build a repair registration tied to an existing plan item.
fn repair(hash: String, anchor: String) -> Mutation {
    Mutation::Register {
        hash,
        anchor,
        item: "fixture:REPAIR".into(),
        function: "start".into(),
        purpose: "Exercise repair lifetime".into(),
        kind: Kind::Repair,
    }
}

/// Count only main first-parent merges and preserve the count on a replacement digest.
#[test]
fn script_gate_repair_uses_five_then_ten_main_landings() {
    let repo = tempfile::tempdir().unwrap();
    let repo = repo.path();
    git(repo, &["init", "--quiet"]);
    let tree = git(repo, &["write-tree"]);
    let anchor = git(repo, &["commit-tree", &tree, "-m", "anchor"]);
    let mut head = git(
        repo,
        &["commit-tree", &tree, "-p", &anchor, "-m", "direct commit"],
    );
    git(repo, &["update-ref", "refs/remotes/origin/main", &head]);
    assert_eq!(landing_count(repo, &anchor), Some(0));
    let mut register = Snapshot::default();
    let original = "a".repeat(64);
    let changed = "b".repeat(64);
    repair(original.clone(), anchor.clone())
        .apply(&mut register, 100, true, None)
        .unwrap();
    for index in 1..=10 {
        let side = git(
            repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &anchor,
                "-m",
                &format!("side {index}"),
            ],
        );
        head = git(
            repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &head,
                "-p",
                &side,
                "-m",
                &format!("merge {index}"),
            ],
        );
        git(repo, &["update-ref", "refs/remotes/origin/main", &head]);
        let count = landing_count(repo, &anchor);
        assert_eq!(count, Some(index));
        let row = register.rows.last().unwrap();
        assert_eq!(row.expiry(200, || count).is_some(), matches!(index, 5 | 10));
        if index == 5 {
            let extension = || Mutation::Extend {
                hash: original.clone(),
            };
            assert!(extension().apply(&mut register, 200, false, count).is_err());
            extension().apply(&mut register, 200, true, count).unwrap();
            assert!(extension().apply(&mut register, 200, true, count).is_err());
            repair(changed.clone(), head.clone())
                .apply(&mut register, 300, true, None)
                .unwrap();
            let row = register.rows.last().unwrap();
            assert_eq!(row.main_at_registration, anchor);
            assert_eq!(row.registered_at, 100);
            assert!(row.extended);
            assert!(register.rows[0].retired);
            assert_eq!(row.expiry(301, || count), None);
        }
    }
}

/// An unverifiable landing history consumes the five-hour fallback exactly once.
#[test]
fn script_gate_history_outage_uses_original_clock() {
    let mut register = Snapshot::default();
    repair("a".repeat(64), "0".repeat(40))
        .apply(&mut register, 100, true, None)
        .unwrap();
    let row = register.rows.last().unwrap();
    assert_eq!(row.expiry(100 + 5 * 3600 - 1, || None), None);
    assert_eq!(
        row.expiry(100 + 5 * 3600, || None),
        Some("main landings unavailable for five hours")
    );
}
