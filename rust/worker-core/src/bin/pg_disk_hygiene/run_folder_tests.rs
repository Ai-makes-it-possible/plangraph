//! Run folders and ended checkouts in a pass with a time limit.
use crate::{
    pressure_tests::{age_tree, support},
    scan_budget_tests::{quiet, Fixture},
};
use pg_worker_core::disk_hygiene::{Budget, HygieneReport};
use std::{
    cell::Cell,
    fs, io,
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

/// A finished run's idle worktree whose repository ignores Python caches, holding `files`.
fn run_tree(fixture: &Fixture, files: &[&str]) -> PathBuf {
    let ignored = "target/\nnode_modules/\n__pycache__\n.pytest_cache\n";
    fs::write(fixture.repo.join(".gitignore"), ignored).unwrap();
    support::git(&fixture.repo, &["commit", "-qam", "ignore caches"]);
    let main = ["update-ref", "refs/remotes/origin/main", "HEAD"];
    support::git(&fixture.repo, &main);
    let tree = support::finished_run(&fixture.repo, &fixture.state);
    for file in files {
        let path = tree.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "cache").unwrap();
    }
    age_tree(&tree, SystemTime::now() - Duration::from_secs(3 * 86_400));
    tree.canonicalize().unwrap()
}

/// A pass on the real clock with no process to protect.
fn plain_pass(fixture: &Fixture) -> HygieneReport {
    let budget = Budget::new(Instant::now(), &Instant::now);
    fixture.pass(&budget, quiet, vec![])
}

const CACHES: [&str; 2] = [
    "tool/__pycache__/module.pyc",
    "tool/.pytest_cache/v/lastfailed",
];

#[test]
fn a_run_folder_is_one_entry_without_python_cache_rows() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    let tree = run_tree(&fixture, &CACHES);
    let record = serde_json::json!({"status":"running","checkout":tree,"repo":fixture.repo});
    let run = fixture.state.join("runs/run-a/record.json");
    fs::write(run, record.to_string()).unwrap();
    let report = plain_pass(&fixture);
    let report = report.report_json().unwrap();
    let text = format!("{}{}", report["kept"], report["actions"]);
    assert!(!text.contains("_cache"), "{text}");
    assert!(!text.contains("__pycache__"), "{text}");
    assert!(tree.join(CACHES[0]).is_file());
}

#[test]
fn a_finished_worktree_with_only_python_caches_is_removed_whole() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    let tree = run_tree(&fixture, &CACHES);
    let report = plain_pass(&fixture);
    assert!(!tree.exists(), "{report:?}");
}

#[test]
fn another_ignored_file_keeps_the_finished_worktree() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    // A file named like a cache folder is not one.
    let tree = run_tree(&fixture, &[CACHES[0], "tool/sub/__pycache__"]);
    let report = plain_pass(&fixture);
    assert!(tree.join("tool/sub/__pycache__").is_file(), "{report:?}");
}

#[test]
fn a_timeout_in_the_finished_run_stage_is_partial() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    let tree = run_tree(&fixture, &[]);
    let asked = Cell::new(false);
    let inventory = |end| match asked.replace(true) {
        false => quiet(end),
        true => Err(io::ErrorKind::TimedOut.into()),
    };
    let budget = Budget::new(Instant::now(), &Instant::now);
    let report = fixture.pass(&budget, inventory, vec![]);
    assert!(tree.is_dir(), "{report:?}");
    let kept = report.kept.iter().find(|row| row.path == tree);
    assert_eq!(kept.map(|row| row.reason), Some("run_budget"), "{report:?}");
    assert_eq!(report.report_json().unwrap()["partial"], true);
    assert_eq!(report.summary.error, None, "{report:?}");
    assert_eq!(report.process_reader, None);
}

#[test]
fn ended_clones_are_handled_before_small_candidates() {
    let configure = |child: &mut std::process::Command| {
        child.env("PLANGRAPH_WORK_COPY_DSN", "invalid registry fixture");
    };
    if !support::isolated_test(configure) {
        return;
    }
    let fixture = Fixture::new();
    support::aged_rust_target(&fixture.trees.join("clean"), 8192);
    let start = Instant::now();
    let passed = Cell::new(Duration::ZERO);
    let clock = || start + passed.get();
    let asked = Cell::new(false);
    let inventory = |end| {
        // The first removal uses up the whole pass.
        if asked.replace(true) {
            passed.set(Duration::from_secs(10_000));
        }
        quiet(end)
    };
    let report = fixture.pass(&Budget::new(start, &clock), inventory, vec![]);
    let skipped = report.summary.skipped.join("\n");
    assert!(
        skipped.contains("disposable work-copy cleanup unavailable"),
        "{skipped}"
    );
}
