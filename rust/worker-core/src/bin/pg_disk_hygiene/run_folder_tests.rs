//! Run folders and ended checkouts in a pass with a time limit.
use crate::{
    pressure_tests::{age_tree, support},
    scan_budget_tests::{names_unreached, quiet, Fixture},
};
use pg_worker_core::disk_hygiene::{Budget, HygieneReport};
use std::{
    cell::Cell,
    fs, io,
    net::TcpListener,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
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
    let row = report.report_json().unwrap();
    assert_eq!(row["partial"], true);
    assert!(names_unreached(&row, &tree), "{row}");
    assert_eq!(report.summary.error, None, "{report:?}");
    assert_eq!(report.process_reader, None);
}

/// Stand in for the registry: note for each connection whether `target` is still there, then
/// hang up.
fn watch_registry(target: PathBuf) -> Receiver<bool> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let dsn = format!("postgres://fixture@{address}/fixture");
    // The isolated test process runs this one test, and no other thread of it reads yet.
    std::env::set_var("PLANGRAPH_WORK_COPY_DSN", dsn);
    let (send, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let _ = send.send(target.is_dir());
            drop(stream);
        }
    });
    seen
}

#[test]
fn ended_clones_are_handled_before_small_candidates() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    let target = support::aged_rust_target(&fixture.trees.join("clean"), 8192);
    let seen = watch_registry(target.clone());
    let report = plain_pass(&fixture);
    let seen: Vec<bool> = seen.try_iter().collect();
    // The run folders are asked for first, then the ended clones: both before a removal.
    assert_eq!(
        seen.get(..2),
        Some(&[true, true][..]),
        "{seen:?} {report:?}"
    );
    assert!(!target.exists(), "{report:?}");
    let skipped = report.summary.skipped.join("\n");
    assert!(
        skipped.contains("disposable work-copy cleanup unavailable"),
        "{skipped}"
    );
}
