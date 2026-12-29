//! Clone census receipts and the shared scan checkpoints.
use super::*;
use crate::scan_budget_tests::{idle_cargo_target, quiet, Fixture, SCAN_STATE};
use pg_worker_core::disk_hygiene::{count_clone_targets, Device, Thresholds};
use std::{
    fs,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
};

/// A clone recognized by discovery with a target that has one descendant file.
fn clone_target(root: &Path, name: &str) -> PathBuf {
    let tree = root.join(name);
    fs::create_dir_all(tree.join(".git")).unwrap();
    let target = tree.join("target");
    fs::create_dir_all(target.join("debug")).unwrap();
    fs::write(target.join("debug/output"), [1; 4096]).unwrap();
    target
}

/// Run an apply census with quiet process evidence, advancing its saved state.
fn count(state: &Path, roots: &[PathBuf], budget: &Budget<'_>) -> HygieneReport {
    let mut report = HygieneReport::new(Duration::ZERO, false);
    count_clone_targets(
        &mut report,
        state,
        roots,
        &[],
        &Ok(Default::default()),
        budget,
    )
    .unwrap();
    report
}

#[test]
/// An unmeasured report-only target cannot turn zero reclamation into a successful pass.
fn census_incompleteness_does_not_hide_zero_progress() {
    let temp = tempfile::tempdir().unwrap();
    let review = temp.path().join("review");
    let state = temp.path().join("state");
    let target = clone_target(&review, "clone");
    let mut budget = Budget::new(Instant::now(), &Instant::now);
    budget.candidate_entries = 1;
    let mut report = count(&state, &[review], &budget);
    let limits = Thresholds {
        alarm_free_bytes: 1,
        cleanup_free_bytes: 2,
    };
    report
        .devices
        .insert(1, Device::new(1, temp.path().to_owned(), Some(1), limits));
    report.sample_end(1, Ok(1), 0);
    let (receipt, queued) = report.persist(&state, || Ok("fixture-worker".into()));
    queued.unwrap();
    let row: serde_json::Value = serde_json::from_slice(&receipt.unwrap()).unwrap();
    assert_eq!(row["census_incomplete"], true, "{row}");
    assert_eq!(row["census_kept"][0]["path"], target.to_str().unwrap());
    assert_eq!(row["partial"], false, "{row}");
    assert!(
        row["error"].as_str().unwrap().contains("zero progress"),
        "{row}"
    );
}

#[test]
/// Use time after the ranking deadline to see a review clone that appeared during cleanup.
fn census_runs_after_reclamation_with_the_remaining_pass_time() {
    if !crate::pressure_tests::support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    let review = fixture.tmp.path().join("review");
    fs::create_dir(&review).unwrap();
    let target = fixture.tmp.path().join(".cache/cargo-target/ordinary");
    idle_cargo_target(&target, 4096);
    let args = [
        "--repo",
        fixture.repo.to_str().unwrap(),
        "--root",
        fixture.trees.to_str().unwrap(),
        "--root",
        review.to_str().unwrap(),
        "--pins",
        fixture.tmp.path().join("pins.json").to_str().unwrap(),
        "--tmp-root",
        fixture.scratch.to_str().unwrap(),
        "--apply",
        "--alarm-free-bytes",
        "1",
        "--cleanup-free-bytes",
        "1",
    ]
    .map(str::to_owned);
    let reclaimed = Arc::new(AtomicBool::new(false));
    let progressed = reclaimed.clone();
    let start = Instant::now();
    let clock = || start + Duration::from_secs(if reclaimed.load(Relaxed) { 200 } else { 0 });
    let expect_counted = review.join("late/target");
    let report = execute_with(
        &args,
        crate::release::ReleasePolicy::Unrestricted,
        &fixture.state,
        fixture.tmp.path(),
        &fixture.tmp.path().join("units"),
        vec![],
        &[],
        &Budget::new(start, &clock),
        Duration::ZERO,
        quiet,
        move |_| {
            if !target.exists() && !progressed.swap(true, Relaxed) {
                clone_target(&review, "late");
            }
            Ok(disk_runtime::DiskSpace {
                free: 0,
                total: 100,
            })
        },
        || Ok((vec![], vec![], None)),
        Default::default(),
    )
    .unwrap();
    assert!(reclaimed.load(Relaxed), "{report:?}");
    assert!(
        report
            .counted_targets
            .iter()
            .any(|row| row.path == expect_counted),
        "{report:?}"
    );
}

#[test]
/// Finish a managed and nested review listing across invocations with a one-entry budget.
fn census_resumes_listing_before_finishing_the_target_round() {
    let temp = tempfile::tempdir().unwrap();
    let root = work_disks::worktree_root(temp.path());
    let review = root.join("project/review");
    let state = temp.path().join("state");
    let targets = ["a", "b", "c"].map(|name| clone_target(&review, name));
    let mut budget = Budget::new(Instant::now(), &Instant::now);
    budget.discovery_entries = 1;
    for newly_reached in 0..=targets.len() {
        let report = count(&state, std::slice::from_ref(&root), &budget);
        assert_eq!(report.counted_targets.len(), newly_reached, "{report:?}");
        assert_eq!(
            report.census_incomplete,
            newly_reached < targets.len(),
            "{report:?}"
        );
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(state.join(SCAN_STATE)).unwrap()).unwrap();
        assert_eq!(
            saved["clones_reached"].as_array().unwrap().len(),
            newly_reached
        );
        if newly_reached == 1 {
            // The visible prefix would wrap if the listing's end were ignored.
            fs::File::open(&report.counted_targets[0].path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH)
                .unwrap();
            budget.discovery_entries = 0;
            budget.rank_entries = 0;
            let stopped = count(&state, std::slice::from_ref(&root), &budget);
            let after: serde_json::Value =
                serde_json::from_slice(&fs::read(state.join(SCAN_STATE)).unwrap()).unwrap();
            assert!(stopped.census_incomplete);
            assert_eq!(after["clones_reached"], saved["clones_reached"]);
            budget.discovery_entries = 1;
            budget.rank_entries = Budget::new(budget.start, budget.clock).rank_entries;
        }
    }
    let report = count(&state, std::slice::from_ref(&root), &budget);
    for target in targets {
        assert!(report.counted_targets.iter().any(|row| row.path == target));
    }
    let new_target = clone_target(&review, "new");
    budget.discovery_entries = 8;
    let report = count(&state, &[root], &budget);
    assert!(!report.census_incomplete, "{report:?}");
    assert!(
        report
            .counted_targets
            .iter()
            .any(|row| row.path == new_target),
        "{report:?}"
    );
}

#[test]
/// Check the current lease even when a previous pass measured the target.
fn census_excludes_a_cached_target_with_a_live_lease() {
    let temp = tempfile::tempdir().unwrap();
    let review = temp.path().join("review");
    let target = clone_target(&review, "clone");
    let state = temp.path().join("state");
    let budget = Budget::new(Instant::now(), &Instant::now);
    let roots = [review];
    assert_eq!(count(&state, &roots, &budget).counted_targets.len(), 1);
    let _lease = pg_worker_core::cargo_cache::writer_lease(&target).unwrap();
    let report = count(&state, &roots, &budget);
    assert!(report.counted_targets.is_empty(), "{report:?}");
    assert!(report
        .census_kept
        .iter()
        .any(|row| row.path == target && row.reason == "leased"));
}

#[test]
/// A descendant can change the size while leaving the target root's metadata alone.
fn census_labels_cached_bytes_as_an_estimate() {
    let temp = tempfile::tempdir().unwrap();
    let review = temp.path().join("review");
    let target = clone_target(&review, "clone");
    let state = temp.path().join("state");
    let roots = [review];
    let budget = Budget::new(Instant::now(), &Instant::now);
    let first = count(&state, &roots, &budget);
    assert_eq!(first.counted_targets[0].reason, "counted");
    fs::write(target.join("debug/output"), vec![1; 256 * 1024]).unwrap();
    let second = count(&state, &roots, &budget);
    assert_eq!(
        second.counted_targets[0].bytes,
        first.counted_targets[0].bytes
    );
    assert_eq!(second.counted_targets[0].reason, "cached_estimate");
}

#[test]
/// A managed root already rejected during validation appears once in the receipt.
fn census_skips_a_managed_root_already_reported_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let root = work_disks::worktree_root(temp.path());
    let mut report = HygieneReport::new(Duration::ZERO, false);
    report.keep_boundary(root.clone(), "root_unavailable");
    count_clone_targets(
        &mut report,
        temp.path(),
        std::slice::from_ref(&root),
        &[],
        &Ok(Default::default()),
        &Budget::new(Instant::now(), &Instant::now),
    )
    .unwrap();
    assert_eq!(report.kept.iter().filter(|row| row.path == root).count(), 1);
    assert!(report.census_incomplete);
    assert!(report.summary.alarm);
}

#[test]
/// Interrupt reclamation after ranking and restart with one non-target slot.
fn a_busy_path_does_not_hold_back_the_checkpoint() {
    use pg_worker_core::disk_hygiene::{reclaim_in_order, Candidate, ReclaimChecks};

    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let paths = ["a", "b", "c"].map(|name| temp.path().join(name));
    let candidates = || {
        paths
            .iter()
            .map(|path| {
                fs::create_dir_all(path).unwrap();
                Candidate::new(path.clone(), temp.path().to_owned(), SystemTime::now()).unwrap()
            })
            .collect()
    };
    let device = std::os::unix::fs::MetadataExt::dev(&temp.path().metadata().unwrap());
    let pass = |entries, busy: bool, interrupt: bool| {
        let mut report = HygieneReport::new(Duration::ZERO, false);
        let limits = Thresholds {
            alarm_free_bytes: 1,
            cleanup_free_bytes: 1,
        };
        report.devices.insert(
            device,
            Device::new(device, temp.path().to_owned(), Some(0), limits),
        );
        let mut budget = Budget::new(Instant::now(), &Instant::now);
        budget.rank_entries = entries;
        let checks = ReclaimChecks {
            protection: &|item, _| Ok((busy && item.path == paths[0]).then_some("busy")),
            inventory: &quiet,
            space: &|_| Ok(0),
        };
        reclaim_in_order(
            &mut report,
            candidates(),
            &budget,
            &checks,
            &|_, _| Ok(Some("busy")),
            Some(&state),
            &mut |_| {
                assert!(!interrupt, "stop after the ranking checkpoint");
            },
        );
    };
    let saved = || -> serde_json::Value {
        serde_json::from_slice(&fs::read(state.join(SCAN_STATE)).unwrap()).unwrap()
    };
    assert!(std::panic::catch_unwind(|| pass(2, true, true)).is_err());
    assert_eq!(saved()["cursor"], paths[1].to_str().unwrap());
    pass(2, false, false);
    assert!(saved()["entries"][paths[2].to_str().unwrap()]["complete"] == true);
    pass(2, false, false);
    assert!(saved()["entries"][paths[0].to_str().unwrap()]["complete"] == true);
}
