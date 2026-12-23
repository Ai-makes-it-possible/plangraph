//! The approved reaper's one extension: failed or given-up work whose head is not merged.
use pg_reap::{classify_reap_worktree, parse_porcelain, Classification::*, Facts, ABANDONED_RULE};

/// An old, clean, unmerged checkout of given-up work whose commit is on a remote.
fn facts() -> Facts {
    serde_json::from_str(r#"{"idle_hours":192,"clean":true,"merged_into_main":false,"pushed":true,"failed":true,"has_claim":false,"live_run":false,"open_pr":false,"in_use_by_process":false,"in_use_by_unit":false,"is_clone_path":false}"#).unwrap()
}

#[test]
fn given_up_work_goes_only_when_nothing_holds_it_and_its_commit_is_on_a_remote() {
    let trees = parse_porcelain(
        "worktree /main\nbare\n\nworktree /wt\nHEAD abc\nbranch refs/heads/lane/a\n",
    )
    .unwrap();
    let verdict = |f: &Facts, old| classify_reap_worktree(&trees[1], f, &trees, old);
    assert_eq!(
        verdict(&facts(), true),
        Eligible {
            rule: ABANDONED_RULE
        }
    );
    assert_eq!(
        verdict(&facts(), false),
        Protected {
            reason: "idle-below-clean-threshold"
        }
    );
    type Change = fn(&mut Facts);
    let held: [(Change, &str); 10] = [
        (|f| f.failed = false, "unmerged-commits"),
        (|f| f.pushed = false, "unpushed-commits"),
        (|f| f.clean = false, "dirty"),
        (|f| f.live_run = true, "live-run"),
        (|f| f.has_claim = true, "claim"),
        (|f| f.open_pr = true, "open-pr"),
        (|f| f.in_use_by_process = true, "process-in-use"),
        (|f| f.in_use_by_unit = true, "unit-in-use"),
        (|f| f.pinned = true, "pinned"),
        (|f| f.is_clone_path = true, "clone-path"),
    ];
    for (change, reason) in held {
        let mut f = facts();
        change(&mut f);
        assert_eq!(verdict(&f, true), Protected { reason }, "{f:?}");
    }
}

#[test]
fn merged_work_keeps_the_shared_rule() {
    let trees = parse_porcelain(
        "worktree /main\nbare\n\nworktree /wt\nHEAD abc\nbranch refs/heads/lane/a\n",
    )
    .unwrap();
    let mut f = facts();
    f.merged_into_main = true;
    assert_eq!(
        classify_reap_worktree(&trees[1], &f, &trees, true),
        Eligible {
            rule: "merged-clean-idle"
        }
    );
}
