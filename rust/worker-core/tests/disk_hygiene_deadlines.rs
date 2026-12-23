//! Every Git identity read ends at the deadline its caller hands down.
#![cfg(target_os = "linux")]
#[path = "support/disk_hygiene.rs"]
#[allow(dead_code)]
mod support;
use pg_worker_core::{
    cleanup_policy::{remove_until, Policy},
    disk_hygiene::{
        sweep_checked_in, sweep_finished_runs_with_units, Guards, HygieneInventory, Thresholds,
    },
};
use std::{
    fs, io,
    path::Path,
    time::{Duration, Instant, SystemTime},
};

#[test]
fn a_repository_read_has_the_shared_limit_and_ends_at_the_deadline_handed_down() {
    let tools = tempfile::tempdir().unwrap();
    if !support::isolated_test(|child| {
        support::slow_git(child, tools.path(), "*--git-common-dir*", "sleep 4")
    }) {
        return;
    }
    let (tmp, repo, trees) = support::fixture();
    let policy = Policy::load().unwrap();
    // Four seconds is a slow host, not a fault.
    assert!(!policy.protects_repo(&repo).unwrap());
    let target = trees.join("clean/target");
    let state = Some(tmp.path());
    let began = Instant::now();
    let end = Some(began + Duration::from_secs(1));
    let removal = remove_until(&target, Some(&repo), state, "fixture", end, || {
        fs::remove_dir_all(&target)
    });
    assert_eq!(removal.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(began.elapsed() < Duration::from_secs(3));
    assert!(target.exists());
    // Once the deadline has passed nothing is unlinked, with or without a read.
    let bare = tmp.path().join("bare");
    fs::create_dir(&bare).unwrap();
    let passed = Some(Instant::now());
    let removal = remove_until(&bare, None, state, "fixture", passed, || {
        fs::remove_dir(&bare)
    });
    assert_eq!(removal.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(bare.exists());
}

/// Age a tree and everything in it past the idle windows.
fn age(path: &Path) {
    let old = SystemTime::now() - Duration::from_secs(25 * 3600);
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            age(&entry.unwrap().path());
        }
    }
    fs::File::open(path).unwrap().set_modified(old).unwrap();
}

#[test]
fn a_refused_last_step_keeps_the_fast_worktree_as_run_budget() {
    let (tmp, repo, trees) = support::fixture();
    let fast = trees.join("tip-fast");
    let at = fast.to_str().unwrap();
    support::git(&repo, &["worktree", "add", "-q", "--detach", at]);
    age(&fast);
    let report = sweep_checked_in(
        &repo,
        &trees,
        &Guards::default(),
        SystemTime::now(),
        u64::MAX,
        Thresholds::default(),
        true,
        Some(tmp.path()),
        None,
        &|| false,
        |_| Ok(true),
    )
    .unwrap();
    assert!(fast.exists(), "{report:?}");
    let kept = format!("{}: run_budget", fast.canonicalize().unwrap().display());
    assert!(report.skipped.contains(&kept), "{report:?}");
    assert!(report.budget_exhausted && report.actions.is_empty());
}

#[test]
fn a_finished_run_probe_ends_at_the_pass_deadline() {
    let tools = tempfile::tempdir().unwrap();
    if !support::isolated_test(|child| {
        support::slow_git(child, tools.path(), "*/run-a/worktree *status*", "sleep 60")
    }) {
        return;
    }
    let (tmp, repo, _) = support::fixture();
    let root = tmp.path().canonicalize().unwrap();
    let run = root.join("runs/run-a");
    let tree = run.join("worktree");
    fs::create_dir_all(&run).unwrap();
    let at = tree.to_str().unwrap();
    support::git(&repo, &["worktree", "add", "-qb", "run-a", at]);
    let record = serde_json::json!({
        "repo": repo, "checkout": tree, "status": "completed", "ended": 1,
        "run_kind": "native-codex"
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    age(&tree);
    let pins = root.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let began = Instant::now();
    let (report, _) = sweep_finished_runs_with_units(
        &root,
        &pins,
        SystemTime::now(),
        began + Duration::from_secs(5),
        true,
        |_| Ok(HygieneInventory::default()),
        &[],
        |_| Ok(false),
    )
    .unwrap();
    assert!(began.elapsed() < Duration::from_secs(15), "{report:?}");
    assert!(tree.exists(), "{report:?}");
    let kept = format!("{}: run_budget", tree.display());
    assert!(report.skipped.contains(&kept), "{report:?}");
    assert!(report.budget_exhausted);
}
