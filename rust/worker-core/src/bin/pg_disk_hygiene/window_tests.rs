//! A busy host with a slow disk: every stage of a pass keeps its own time window.
use super::pressure_tests::{age_tree, support};
use super::{execute_with, Budget};
use pg_worker_core::disk_hygiene::{
    reclaim_with_final_protection, source_failed, Candidate, Device, HygieneInventory,
    HygieneReport, ReclaimChecks, Thresholds,
};
use std::{
    cell::{Cell, RefCell},
    fs, io,
    os::unix::fs::MetadataExt,
    path::Path,
    time::{Duration, Instant, SystemTime},
};

/// One pass over `scratch` in which discovery's last step takes `discovery` of fake time.
fn pass(root: &Path, repo: &Path, trees: &Path, discovery: Duration) -> HygieneReport {
    let pins = root.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--root",
        trees.to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--apply",
    ]
    .map(str::to_owned);
    // Real probes read the real clock: discovery ends at the present instant.
    let start = Instant::now() - discovery;
    let now = Cell::new(start);
    let clock = || now.get();
    let slow = Cell::new(true);
    execute_with(
        &args,
        crate::release::ReleasePolicy::Unrestricted,
        root,
        &root.join("home"),
        &root.join("units"),
        vec![],
        &[root.join("writers")],
        &Budget::new(start, &clock),
        Duration::ZERO,
        |_| Ok(HygieneInventory::default()),
        |_| {
            // The device samples end discovery, after every candidate has been found.
            if slow.replace(false) {
                now.set(now.get() + discovery);
            }
            Ok(pg_worker_core::disk_runtime::DiskSpace {
                free: 90 << 30,
                total: 100 << 30,
            })
        },
        || Ok((vec![root.join("scratch")], vec![], None)),
        Default::default(),
    )
    .unwrap()
}

/// A standalone writer clone whose ignored Cargo cache has been idle for two days.
fn clone(root: &Path, name: &str) -> std::path::PathBuf {
    let tree = root.join("writers").join(name);
    let target = tree.join("rust/target");
    fs::create_dir_all(&target).unwrap();
    support::git(&tree, &["init", "--quiet"]);
    fs::write(tree.join(".gitignore"), "rust/target/\n").unwrap();
    fs::write(
        target.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    fs::write(target.join("data"), vec![1; 8192]).unwrap();
    age_tree(&target, SystemTime::now() - Duration::from_secs(48 * 3600));
    target
}

/// Discovery that uses its whole window leaves ranking and reclamation their own.
#[test]
fn discovery_using_its_whole_window_still_ranks_and_removes() {
    let (fixture, repo, trees) = support::fixture();
    let root = fixture.path().canonicalize().unwrap();
    let idle = clone(&root, "idle");
    let report = pass(&root, &repo, &trees, Duration::from_secs(100));
    assert!(!idle.exists(), "{report:?}");
    assert!(report.summary.error.is_none(), "{report:?}");
}

/// Idle artifacts below `root`, the first name the largest.
fn artifacts(root: &Path, names: &[&str]) -> Vec<Candidate> {
    let cutoff = SystemTime::now();
    names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("data"), vec![1; (names.len() - index) * 8192]).unwrap();
            age_tree(&path, cutoff - Duration::from_secs(3600));
            Candidate::new(path, root.to_path_buf(), cutoff).unwrap()
        })
        .collect()
}

/// A device that stays below its floor, so that every eligible candidate is wanted.
fn full_disk(root: &Path, dry_run: bool) -> HygieneReport {
    let mut report = HygieneReport::new(Duration::ZERO, dry_run);
    let id = root.metadata().unwrap().dev();
    let limits = Thresholds {
        alarm_free_bytes: 1 << 40,
        cleanup_free_bytes: 1 << 40,
    };
    let row = Device::new(id, root.to_path_buf(), Some(0), limits);
    report.devices.insert(id, row);
    report
}

fn reason(report: &HygieneReport, root: &Path, name: &str) -> Option<&'static str> {
    let path = root.join(name);
    let row = report.kept.iter().find(|row| row.path == path);
    row.map(|row| row.reason)
}

fn name(item: &Candidate) -> String {
    item.path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

type Check<'a> = dyn Fn(&Candidate, Instant) -> io::Result<Option<&'static str>> + 'a;

/// Reclaim with fakes for the two protection checks and an always empty process inventory.
fn reclaim_with(
    report: &mut HygieneReport,
    items: Vec<Candidate>,
    budget: &Budget<'_>,
    first: &Check<'_>,
    last: &Check<'_>,
    state: Option<&Path>,
) -> bool {
    let checks = ReclaimChecks {
        protection: first,
        inventory: &|_| Ok(HygieneInventory::default()),
        space: &|_| Ok(0),
    };
    reclaim_with_final_protection(report, items, budget, &checks, last, state)
}

/// A time-out or an error of one check keeps that candidate and the pass goes on.
#[test]
fn one_failed_check_keeps_only_its_candidate() {
    for at_removal in [false, true] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let items = artifacts(&root, &["a", "slow", "b", "broken", "c"]);
        let start = Instant::now();
        let clock = || start;
        let fails = |item: &Candidate, _| match name(item).as_str() {
            "slow" => Err(io::ErrorKind::TimedOut.into()),
            "broken" => Err(io::Error::other("fixture git failed")),
            _ => Ok(None),
        };
        let clean = |_: &Candidate, _| Ok(None);
        let (first, last): (&Check<'_>, &Check<'_>) = if at_removal {
            (&clean, &fails)
        } else {
            (&fails, &clean)
        };
        let mut report = full_disk(&root, false);
        let budget = Budget::new(start, &clock);
        assert!(reclaim_with(&mut report, items, &budget, first, last, None));
        assert!(report.summary.error.is_none(), "{report:?}");
        for gone in ["a", "b", "c"] {
            assert!(!root.join(gone).exists(), "{gone}: {report:?}");
        }
        assert_eq!(reason(&report, &root, "slow"), Some("check_timed_out"));
        assert_eq!(reason(&report, &root, "broken"), Some("check_failed"));
        assert!(report
            .summary
            .skipped
            .iter()
            .any(|row| row.contains("broken") && row.contains("fixture git failed")));
        let json = report.report_json().unwrap();
        let checked = if at_removal { 5 } else { 4 };
        assert_eq!(
            json["coverage"],
            format!("candidates found=5 checked={checked} kept_by_time=1 removed=3 roots_left=0")
        );
    }
}

/// A shared protection source that fails keeps everything, at either check.
#[test]
fn a_failed_shared_source_keeps_every_candidate() {
    for at_removal in [false, true] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let items = artifacts(&root, &["a", "b"]);
        let start = Instant::now();
        let clock = || start;
        let fails = |_: &Candidate, _| Err(source_failed(io::Error::other("fixture pins")));
        let clean = |_: &Candidate, _| Ok(None);
        let (first, last): (&Check<'_>, &Check<'_>) = if at_removal {
            (&clean, &fails)
        } else {
            (&fails, &clean)
        };
        let mut report = full_disk(&root, false);
        let budget = Budget::new(start, &clock);
        assert!(!reclaim_with(
            &mut report,
            items,
            &budget,
            first,
            last,
            None
        ));
        assert_eq!(report.summary.error.as_deref(), Some("fixture pins"));
        assert!(root.join("a").exists() && root.join("b").exists());
        assert_eq!(reason(&report, &root, "a"), Some("probe_unavailable"));
        assert_eq!(reason(&report, &root, "b"), Some("probe_unavailable"));
    }
}

/// A candidate refused at the end of a window is not removed under the next candidate's checks.
#[test]
fn a_refusal_at_the_window_end_holds_in_the_next_window() {
    for refusal in [Some("busy"), None] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let items = artifacts(&root, &["refused", "other"]);
        let start = Instant::now();
        let now = Cell::new(start);
        let clock = || now.get();
        let last = |item: &Candidate, _| {
            if name(item) != "refused" {
                return Ok(None);
            }
            now.set(start + Duration::from_secs(61));
            match refusal {
                Some(reason) => Ok(Some(reason)),
                None => Err(io::ErrorKind::TimedOut.into()),
            }
        };
        let mut report = full_disk(&root, false);
        let budget = Budget::new(start, &clock);
        let clean = |_: &Candidate, _| Ok(None);
        assert!(reclaim_with(
            &mut report,
            items,
            &budget,
            &clean,
            &last,
            None
        ));
        assert!(root.join("refused").exists(), "{report:?}");
        assert!(!root.join("other").exists(), "{report:?}");
    }
}

/// Checks that do not fit one window continue with the next candidate in the next pass.
#[test]
fn a_cut_check_window_resumes_with_the_next_candidate() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let state = root.join("state");
    let items = artifacts(&root, &["a", "b", "c", "d", "e"]);
    let pass = || {
        let start = Instant::now();
        let now = Cell::new(start);
        let clock = || now.get();
        let seen = RefCell::new(String::new());
        // Each check takes 20 of the window's 45 seconds and keeps its candidate.
        let slow = |item: &Candidate, _| {
            seen.borrow_mut().push_str(&name(item));
            now.set(now.get() + Duration::from_secs(20));
            Ok(Some("busy"))
        };
        let mut report = full_disk(&root, false);
        let budget = Budget::new(start, &clock);
        assert!(reclaim_with(
            &mut report,
            items.clone(),
            &budget,
            &slow,
            &slow,
            Some(&state)
        ));
        let json = report.report_json().unwrap();
        assert_eq!(
            json["coverage"],
            "candidates found=5 checked=3 kept_by_time=2 removed=0 roots_left=0"
        );
        seen.into_inner()
    };
    assert_eq!(pass(), "abc");
    assert_eq!(pass(), "dea");
    assert_eq!(pass(), "bcd");
}
