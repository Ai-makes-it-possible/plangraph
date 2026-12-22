//! A discovery that is cut resumes at the root it did not finish.
use super::{pressure_tests::support, Budget};
use pg_worker_core::{
    disk_hygiene::{Candidate, HygieneReport, Layout, Thresholds},
    disk_runtime::DiskSpace,
};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

/// Three scratch roots of ten entries each, and an entry budget that covers one and a part.
struct Roots {
    fixture: tempfile::TempDir,
    repo: PathBuf,
    scratch: Vec<PathBuf>,
}

impl Roots {
    fn new() -> Self {
        let (fixture, repo, _) = support::fixture();
        let root = fixture.path().canonicalize().unwrap();
        let scratch: Vec<_> = ["one", "two", "three"].map(|name| root.join(name)).into();
        for dir in &scratch {
            for index in 0..10 {
                fs::create_dir_all(dir.join(format!("pg-{index}"))).unwrap();
            }
        }
        Self {
            fixture,
            repo,
            scratch,
        }
    }

    /// One discovery as a fresh process would run it.
    fn discover(&self, worktrees: &[PathBuf], entries: usize) -> (Vec<Candidate>, HygieneReport) {
        let home = self.fixture.path().join("home");
        let layout = Layout {
            repo: &self.repo,
            roots: worktrees,
            scratch: &self.scratch,
            shared: &[],
            home: &home,
            cache: Some(&home.join("cache")),
            shm: None,
            cap: 1024,
        };
        let start = Instant::now();
        let clock = || start;
        let mut budget = Budget::new(start, &clock);
        budget.discovery_entries = entries;
        let mut report = HygieneReport::new(Duration::ZERO, true);
        let found = layout
            .discover_with_build_mounts(
                &mut report,
                &budget,
                Thresholds::default(),
                |_| {
                    Ok(DiskSpace {
                        free: 90,
                        total: 100,
                    })
                },
                None,
                (&[], &[]),
                None,
                Some(&self.state()),
                &[],
            )
            .unwrap();
        (found, report)
    }

    /// The scratch roots seen completely, the roots left and the report's notes.
    fn pass(&self) -> (Vec<&'static str>, Vec<String>, Vec<String>) {
        let (found, report) = self.discover(&[], 45);
        let complete = ["one", "two", "three"]
            .into_iter()
            .zip(&self.scratch)
            .filter(|(_, dir)| {
                found
                    .iter()
                    .filter(|item| item.path.starts_with(dir))
                    .count()
                    == 10
            })
            .map(|(name, _)| name)
            .collect();
        (complete, report.roots_left, report.summary.skipped)
    }

    fn state(&self) -> PathBuf {
        self.fixture.path().join("state")
    }

    fn label(&self, index: usize) -> String {
        format!("targets:{}", self.scratch[index].display())
    }
}

/// A cut discovery resumes with the cut root after a restart, and every root gets its turn.
#[test]
fn a_cut_discovery_resumes_with_the_next_root() {
    let roots = Roots::new();
    for (seen, next) in [("one", 1), ("two", 2), ("three", 0), ("one", 1)] {
        let (complete, left, _) = roots.pass();
        assert!(complete.contains(&seen), "{seen}: {complete:?} {left:?}");
        assert!(left.contains(&roots.label(next)), "{next}: {left:?}");
    }
}

/// A damaged cursor or another list of roots starts at the first root.
#[test]
fn a_damaged_cursor_starts_at_the_first_root() {
    let roots = Roots::new();
    let cursor = roots.state().join("disk-hygiene-cursor.json");
    assert_eq!(roots.pass().0, ["one"]);
    assert!(cursor.is_file());
    fs::write(&cursor, "{\"next_root\":").unwrap();
    let (complete, _, skipped) = roots.pass();
    assert_eq!(complete, ["one"]);
    assert!(skipped.iter().any(|row| row.contains("cursor unusable")));
    fs::write(&cursor, r#"{"roots":["targets:/gone"],"next_root":0}"#).unwrap();
    assert_eq!(roots.pass().0, ["one"]);
}

/// A scratch root does not take over a worktree cache while the worktree listing is not seen.
#[test]
fn an_unseen_worktree_listing_keeps_its_caches_from_other_roots() {
    let roots = Roots::new();
    let tree = roots.scratch[0].join("tree");
    support::git(
        &roots.repo,
        &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()],
    );
    // Marked as Cargo output, so that the scratch root recognizes it by itself too.
    fs::create_dir_all(tree.join("target/debug")).unwrap();
    fs::write(tree.join("target/.rustc_info.json"), "{}").unwrap();
    let area = [roots.scratch[0].clone()];
    let has_cache = |found: &[Candidate]| found.iter().any(|item| item.path == tree.join("target"));
    let (found, _) = roots.discover(&area, 1000);
    assert!(has_cache(&found));
    // With no entries at all, the report lists every root in configured order.
    let (_, listed) = roots.discover(&area, 0);
    let labels = listed.roots_left;
    let first = labels.iter().position(|label| *label == roots.label(0));
    let cursor = serde_json::json!({"roots": labels, "next_root": first.unwrap()});
    fs::write(
        roots.state().join("disk-hygiene-cursor.json"),
        cursor.to_string(),
    )
    .unwrap();
    // Enough for the first scratch root, not for the second; the listing is last and unseen.
    let (found, report) = roots.discover(&area, 65);
    assert!(!report.roots_left.contains(&roots.label(0)));
    assert!(report
        .roots_left
        .iter()
        .any(|label| label.starts_with("worktrees:")));
    assert!(!has_cache(&found), "{:?}", report.roots_left);
}
