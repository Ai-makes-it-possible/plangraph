use super::{CopyState, WorkCopy};
use crate::work_disks::CheckoutKind;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// A registry row below a folder that does not exist: its verification fails at once.
fn row(name: &str, state: CopyState, size_bytes: u64) -> WorkCopy {
    WorkCopy {
        host: "fixture".into(),
        project: "sample".into(),
        path: PathBuf::from("/fixture-none").join(name),
        repository: None,
        kind: CheckoutKind::Review,
        run_id: None,
        item_keys: Vec::new(),
        head: None,
        creation_head: None,
        state,
        size_bytes,
        last_use: 0,
        present: true,
    }
}

/// The stage takes the largest clone first and names the ended ones its time did not reach.
#[test]
fn clones_are_taken_largest_first_and_unreached_ones_are_named() {
    let rows = [
        row("small", CopyState::Live, 1),
        row("large", CopyState::Live, 100),
    ];
    let plan = |rows: &[WorkCopy], end| {
        let can_remove = |_: &Path| Ok(true);
        let none = None::<fn(&WorkCopy) -> std::io::Result<u64>>;
        super::reap_candidates(rows, &[], end, can_remove, none)
    };
    let report = plan(&rows, Instant::now() + Duration::from_secs(60));
    assert!(report.skipped[0].contains("large"), "{:?}", report.skipped);
    assert!(report.timed_out.is_empty());

    let rows = [
        row("small", CopyState::Ended, 1),
        row("live", CopyState::Live, 50),
        row("large", CopyState::Merged, 100),
    ];
    let report = plan(&rows, Instant::now());
    assert!(report.budget_exhausted);
    let named = [&rows[2], &rows[0]].map(|row| (row.path.clone(), Some(row.size_bytes)));
    assert_eq!(report.timed_out, named);
}

/// A Git that never answers ends the proof of a clone at the stage deadline.
#[cfg(unix)]
#[test]
fn a_hung_git_of_the_clone_proof_ends_at_the_deadline() {
    const CHILD: &str = "PLANGRAPH_TEST_HUNG_CLONE_GIT";
    if std::env::var_os(CHILD).is_none() {
        let stub = tempfile::tempdir().unwrap();
        let body = "#!/bin/sh\nexec sleep 30\n";
        crate::executable_test_support::write_script(stub.path(), "git", body);
        let inherited = std::env::var_os("PATH").unwrap();
        let dirs = std::iter::once(stub.path().to_path_buf());
        let path = std::env::join_paths(dirs.chain(std::env::split_paths(&inherited))).unwrap();
        let name = std::thread::current().name().unwrap().to_owned();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name])
            .env(CHILD, "1")
            .env("PATH", path)
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let layout = tempfile::tempdir().unwrap();
    let root = layout.path().canonicalize().unwrap();
    let checkout = root.join("sample/review/checkout");
    let source = root.join("source");
    std::fs::create_dir_all(checkout.join(".git")).unwrap();
    std::fs::create_dir(&source).unwrap();
    let mut clone = row("checkout", CopyState::Ended, 0);
    clone.path = checkout;
    clone.repository = Some(source);
    clone.creation_head = Some("a".repeat(40));
    let start = Instant::now();
    let end = Some(start + Duration::from_secs(2));
    let error = super::reap_proof::verify_disposable_until(&clone, &[root], end).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut, "{error}");
    assert!(start.elapsed() < Duration::from_secs(10));
}
