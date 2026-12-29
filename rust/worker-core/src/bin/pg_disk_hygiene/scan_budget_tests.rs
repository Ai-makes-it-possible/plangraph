//! A pass under its time limit: what it reaches first, what it reports and what it resumes.
use crate::{
    execute_with,
    pressure_tests::{age_tree, support},
};
use pg_worker_core::{
    disk_hygiene::{Budget, Device, HygieneInventory, HygieneReport, Thresholds},
    disk_runtime::DiskSpace,
};
use std::{
    cell::Cell,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant, SystemTime},
};

pub(super) const SCAN_STATE: &str = "disk-hygiene-scan.json";

/// A private repository, worktree root, scratch root and state directory for applying passes.
pub(super) struct Fixture {
    pub tmp: tempfile::TempDir,
    pub repo: PathBuf,
    pub trees: PathBuf,
    pub state: PathBuf,
    pub scratch: PathBuf,
    /// Set once a pass has sampled its devices, which ends its discovery.
    pub sampled: Arc<AtomicBool>,
}

impl Fixture {
    /// A fixture whose worktrees hold no build target yet.
    pub fn new() -> Self {
        let (tmp, repo, trees) = support::fixture();
        for name in ["pinned", "dirty", "live", "clean"] {
            fs::remove_dir_all(trees.join(name).join("target")).unwrap();
        }
        fs::write(tmp.path().join("pins.json"), "[]").unwrap();
        let scratch = tmp.path().join("scratch");
        fs::create_dir(&scratch).unwrap();
        let scratch = scratch.canonicalize().unwrap();
        let state = tmp.path().join("state");
        Self {
            tmp,
            repo,
            trees,
            state,
            scratch,
            sampled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// One `--apply` pass on a filesystem with no free space.
    pub fn pass(
        &self,
        budget: &Budget<'_>,
        inventory: impl Fn(Instant) -> io::Result<HygieneInventory>,
        shared: Vec<PathBuf>,
    ) -> HygieneReport {
        let pins = self.tmp.path().join("pins.json");
        let args = [
            "--repo",
            self.repo.to_str().unwrap(),
            "--root",
            self.trees.to_str().unwrap(),
            "--pins",
            pins.to_str().unwrap(),
            "--tmp-root",
            self.scratch.to_str().unwrap(),
            "--apply",
            "--alarm-free-bytes",
            "1",
            "--cleanup-free-bytes",
            "1",
        ]
        .map(str::to_owned);
        let sampled = self.sampled.clone();
        execute_with(
            &args,
            crate::release::ReleasePolicy::Unrestricted,
            &self.state,
            self.tmp.path(),
            &self.tmp.path().join("units"),
            vec![],
            &[],
            budget,
            Duration::ZERO,
            inventory,
            move |_| {
                sampled.store(true, Relaxed);
                Ok(DiskSpace {
                    free: 0,
                    total: 100,
                })
            },
            || Ok((vec![], shared, None)),
            Default::default(),
        )
        .unwrap()
    }

    /// The stored scan of the last pass.
    fn scan_state(&self) -> serde_json::Value {
        serde_json::from_slice(&fs::read(self.state.join(SCAN_STATE)).unwrap()).unwrap()
    }
}

/// An inventory that finds no process.
pub(super) fn quiet(_: Instant) -> io::Result<HygieneInventory> {
    Ok(HygieneInventory::default())
}

/// The time `days` before now.
fn days_ago(days: u64) -> SystemTime {
    SystemTime::now() - Duration::from_secs(days * 86_400)
}

/// An idle Cargo target that holds `bytes` of output.
pub(super) fn idle_cargo_target(path: &Path, bytes: usize) {
    fs::create_dir_all(path.join("debug")).unwrap();
    fs::write(path.join(".rustc_info.json"), "{}").unwrap();
    fs::write(path.join("debug/output"), vec![0u8; bytes]).unwrap();
    age_tree(path, days_ago(3));
}

/// A shared root with one per-run target whose run is stored as `record`.
fn run_target(fixture: &Fixture, record: &str) -> (PathBuf, PathBuf) {
    let shared = fixture.tmp.path().join("shared");
    let target = shared.join("run-abcdef12");
    idle_cargo_target(&target, 4096);
    let run = fixture.state.join("runs/run-abcdef12");
    fs::create_dir_all(&run).unwrap();
    fs::write(run.join("record.json"), record).unwrap();
    (shared, target.canonicalize().unwrap())
}

#[test]
fn a_deadline_in_a_protection_probe_is_partial_not_failed() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    let (shared, target) = run_target(&fixture, r#"{"status":"completed"}"#);
    // Every read with a real deadline is past it; the pass clock itself never moves.
    let start = Instant::now() - Duration::from_secs(1000);
    let clock = || start;
    let mut budget = Budget::new(start, &clock);
    [budget.rank_for, budget.first_for, budget.pass_for] = [10, 20, 30].map(Duration::from_secs);
    let report = fixture.pass(&budget, quiet, vec![shared]);
    assert!(target.is_dir(), "{report:?}");
    let kept = report.kept.iter().find(|row| row.path == target);
    assert_eq!(kept.map(|row| row.reason), Some("run_budget"), "{report:?}");
    let row = report.report_json().unwrap();
    assert_eq!(row["partial"], true);
    assert!(names_unreached(&row, &target), "{row}");
    assert_eq!(report.summary.error, None, "{report:?}");
}

/// Whether the report row names `path` as not reached for lack of time.
pub(super) fn names_unreached(row: &serde_json::Value, path: &Path) -> bool {
    let named = row["not_reached"].as_array().unwrap();
    let path = path.to_str().unwrap();
    named
        .iter()
        .any(|row| row["path"] == path && row["reason"] == "run_budget")
}

#[test]
fn a_non_deadline_probe_error_still_fails() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    let (shared, target) = run_target(&fixture, r#"{"status":"completed","repo":""}"#);
    let start = Instant::now();
    let clock = || start;
    let report = fixture.pass(&Budget::new(start, &clock), quiet, vec![shared]);
    assert!(target.is_dir(), "{report:?}");
    assert!(report.summary.error.is_some(), "{report:?}");
    assert_eq!(report.report_json().unwrap()["partial"], false);
}

#[test]
fn zero_progress_of_a_partial_pass_queues_the_alert_without_error() {
    let state = tempfile::tempdir().unwrap();
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let limits = Thresholds {
        alarm_free_bytes: 10,
        cleanup_free_bytes: 20,
    };
    let root = state.path().to_path_buf();
    report
        .devices
        .insert(1, Device::new(1, root, Some(0), limits));
    report.sample_end(1, Ok(0), 0);
    report.budget_exhausted = true;
    let asked = Cell::new(false);
    let (row, queued) = report.persist(state.path(), || {
        asked.set(true);
        Ok("fixture-worker".into())
    });
    queued.unwrap();
    assert!(asked.get());
    let row: serde_json::Value = serde_json::from_slice(&row.unwrap()).unwrap();
    assert_eq!(row["error"], serde_json::Value::Null);
    assert_eq!(row["alarm"], true);
    assert_eq!(row["partial"], true);
}

#[test]
fn five_thousand_small_folders_and_two_large_targets_report_both_targets() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    for index in 0..5000 {
        let folder = fixture.scratch.join(format!("run-{index}"));
        fs::create_dir(&folder).unwrap();
        fs::File::open(&folder)
            .unwrap()
            .set_modified(days_ago(3))
            .unwrap();
    }
    // Discovery lists these after every scratch folder.
    let containers = fixture.tmp.path().join(".cache/cargo-target");
    let targets = ["first", "second"].map(|name| containers.join(name));
    for target in &targets {
        idle_cargo_target(target, 1 << 20);
    }
    // Discovery takes no time; after it each look at the clock takes one second.
    let passed = Cell::new(Duration::ZERO);
    let start = Instant::now();
    let clock = || {
        if fixture.sampled.load(Relaxed) {
            passed.set(passed.get() + Duration::from_secs(1));
        }
        start + passed.get()
    };
    let mut budget = Budget::new(start, &clock);
    [budget.rank_for, budget.first_for, budget.pass_for] =
        [3000, 5000, 8000].map(Duration::from_secs);
    budget.refresh_for = Duration::from_secs(500);
    budget.candidate_for = Duration::from_secs(100_000);
    budget.discovery_entries = 100_000;
    let report = fixture.pass(&budget, quiet, vec![]);
    assert!(targets.iter().all(|target| !target.exists()), "{report:?}");
    assert_eq!(report.report_json().unwrap()["partial"], true);
    assert_eq!(report.summary.error, None);
}

#[test]
fn a_second_pass_starts_where_the_first_stopped() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    for index in 0..8 {
        let folder = fixture.scratch.join(format!("run-{index}"));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("new"), "young").unwrap();
    }
    let pass = || {
        let start = Instant::now();
        let mut budget = Budget::new(start, &Instant::now);
        budget.rank_entries = 2;
        budget.refresh_for = Duration::ZERO;
        fixture.pass(&budget, quiet, vec![]);
        let state = fixture.scan_state();
        let cursor = state["cursor"].as_str().unwrap().to_owned();
        (cursor, state["entries"].as_object().unwrap().len())
    };
    let (first, second) = (pass(), pass());
    assert!(second.0 > first.0, "{first:?} {second:?}");
    assert!(second.1 > first.1, "{first:?} {second:?}");
}

#[test]
fn unchanged_entries_are_not_measured_again() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    let folder = fixture.scratch.join("run-0");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("output"), [0u8; 4096]).unwrap();
    age_tree(&folder, days_ago(3));
    // No time to remove anything: the folder stays for the next pass.
    let bytes = || {
        let start = Instant::now();
        let mut budget = Budget::new(start, &Instant::now);
        [budget.first_for, budget.pass_for] = [Duration::ZERO; 2];
        let report = fixture.pass(&budget, quiet, vec![]);
        let row = report.kept.iter().find(|row| row.path == folder);
        row.and_then(|row| row.bytes).unwrap()
    };
    let measured = bytes();
    let mut state = fixture.scan_state();
    state["entries"][folder.to_str().unwrap()]["bytes"] = 12_345.into();
    fs::write(fixture.state.join(SCAN_STATE), state.to_string()).unwrap();
    assert_eq!(bytes(), 12_345);
    let changed = fs::File::open(&folder).unwrap();
    changed.set_modified(days_ago(2)).unwrap();
    assert_eq!(bytes(), measured);
}

#[test]
fn a_bad_state_file_is_replaced() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    fs::create_dir(&fixture.state).unwrap();
    fs::write(fixture.state.join(SCAN_STATE), "not json").unwrap();
    let start = Instant::now();
    let report = fixture.pass(&Budget::new(start, &Instant::now), quiet, vec![]);
    assert!(fixture.scan_state()["entries"].is_object());
    assert!(report
        .summary
        .skipped
        .iter()
        .any(|row| row.starts_with("scan state reset:")));
}

#[test]
/// Invalidate the first target's cache so the cursor must yield to the pending target.
fn an_unfinished_target_round_resumes_after_restart() {
    if !support::isolated_test(|_| {}) {
        return;
    }
    let fixture = Fixture::new();
    let shared = fixture.tmp.path().join(".cache/cargo-target");
    let targets = ["a", "b"].map(|name| shared.join(name));
    for target in &targets {
        idle_cargo_target(target, 4096);
    }
    let pass = |entries| {
        let start = Instant::now();
        let mut budget = Budget::new(start, &Instant::now);
        budget.rank_entries = entries;
        [budget.first_for, budget.pass_for] = [Duration::ZERO; 2];
        fixture.pass(&budget, quiet, vec![]);
        fixture.scan_state()
    };
    let progress = |state: &serde_json::Value| state["targets_reached"].as_array().unwrap().len();
    assert_eq!(progress(&pass(1)), 0);
    let first = pass(5);
    assert_eq!(progress(&first), 1);
    let reached = first["targets_reached"][0].as_str().unwrap();
    fs::File::open(reached)
        .unwrap()
        .set_modified(days_ago(2))
        .unwrap();
    let final_state = pass(5);
    let pending = targets
        .iter()
        .find(|path| **path != Path::new(reached))
        .unwrap();
    assert_eq!(progress(&final_state), 2);
    assert_eq!(
        final_state["entries"][pending.to_str().unwrap()]["complete"],
        true
    );
    assert_eq!(final_state["entries"][reached], first["entries"][reached]);
}
