use crate::{
    execute_with,
    pressure_tests::{age_tree, support},
    tests::slot,
};
use pg_worker_core::{
    disk_hygiene::{Budget, HygieneInventory, HygieneReport},
    disk_runtime::DiskSpace,
};
use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

#[test]
fn round2_protections_published_after_ranking_are_seen_before_removal() {
    enum Publication {
        Pin,
        Run,
        Unit,
    }
    for publication in [Publication::Pin, Publication::Run, Publication::Unit] {
        let (tmp, repo, trees) = support::fixture();
        let pins = tmp.path().join("pins.json");
        fs::write(&pins, "[]").unwrap();
        let target = tmp.path().join("shared/aged");
        slot(&target);
        age_tree(&target, SystemTime::now() - Duration::from_secs(7 * 86_400));
        let state = tmp.path().join("state");
        let record_path = state.join("runs/fixture/record.json");
        let units = tmp.path().join("units");
        let write = |path: &Path, bytes: &[u8]| {
            pg_worker_core::run::record_io::atomic_write_private(path, bytes).unwrap()
        };
        write(&record_path, br#"{"status":"completed"}"#);
        let start = Instant::now();
        let clock = || start;
        let budget = Budget::new(start, &clock);
        let args = [
            "--repo",
            repo.to_str().unwrap(),
            "--root",
            trees.to_str().unwrap(),
            "--pins",
            pins.to_str().unwrap(),
            "--apply",
            "--alarm-free-bytes",
            "1",
            "--cleanup-free-bytes",
            "1",
        ]
        .map(str::to_owned);
        let sampled = Cell::new(false);
        let inventory = |_| {
            if sampled.replace(true) {
                match publication {
                    Publication::Pin => write(&pins, &serde_json::to_vec(&[&target]).unwrap()),
                    Publication::Run => {
                        let record = serde_json::json!({"status":"running","checkout":target});
                        write(&record_path, &serde_json::to_vec(&record).unwrap());
                    }
                    Publication::Unit => {
                        let unit = format!("[Service]\nWorkingDirectory={}\n", target.display());
                        write(&units.join("fixture.service"), unit.as_bytes());
                    }
                }
            }
            Ok(HygieneInventory::default())
        };
        let report = execute_with(
            &args,
            crate::release::ReleasePolicy::Unrestricted,
            &state,
            tmp.path(),
            &units,
            vec![],
            (&[], true),
            &budget,
            Duration::ZERO,
            inventory,
            |_| {
                Ok(DiskSpace {
                    free: 0,
                    total: 100,
                })
            },
            || Ok((vec![], vec![target.parent().unwrap().to_path_buf()], None)),
            Default::default(),
        )
        .unwrap();
        assert!(target.join("debug").is_dir(), "{report:?}");
        let reason = match publication {
            Publication::Run => "busy",
            Publication::Pin | Publication::Unit => "pinned",
        };
        assert!(
            report
                .kept
                .iter()
                .any(|row| row.path == target && row.reason == reason),
            "{report:?}"
        );
    }
}

/// One scheduled pass in a child whose `git` runs `delay` for `slow`, after `prepare` added the
/// tree under test. The stages are 3 s, 5 s and `pass` seconds.
struct Scheduled {
    report: HygieneReport,
    repo: PathBuf,
    tree: PathBuf,
    spent: Duration,
    _tmp: tempfile::TempDir,
}

fn scheduled(
    slow: &str,
    delay: &str,
    pass: u64,
    prepare: fn(&Path, &Path) -> PathBuf,
) -> Option<Scheduled> {
    let tools = tempfile::tempdir().unwrap();
    if !support::isolated_test(|child| support::slow_git(child, tools.path(), slow, delay)) {
        return None;
    }
    let (tmp, repo, trees) = support::fixture();
    let tree = prepare(&repo, &trees);
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--root",
        trees.to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--apply",
        "--alarm-free-bytes",
        "1",
        "--cleanup-free-bytes",
        "18446744073709551615",
    ]
    .map(str::to_owned);
    let began = Instant::now();
    let mut budget = Budget::new(began, &Instant::now);
    [budget.rank_for, budget.first_for, budget.pass_for] = [3, 5, pass].map(Duration::from_secs);
    let report = execute_with(
        &args,
        crate::release::ReleasePolicy::Unrestricted,
        &tmp.path().join("state"),
        tmp.path(),
        &tmp.path().join("units"),
        vec![],
        (&[], true),
        &budget,
        Duration::ZERO,
        |_| Ok(HygieneInventory::default()),
        support::floor::full_disk,
        || Ok((vec![], vec![], None)),
        Default::default(),
    )
    .unwrap();
    let spent = began.elapsed();
    Some(Scheduled {
        report,
        repo,
        tree,
        spent,
        _tmp: tmp,
    })
}

/// An idle rebuildable target, removed by the reclaim stage.
fn idle_target(_: &Path, trees: &Path) -> PathBuf {
    support::aged_rust_target(&trees.join("clean"), 8192)
}

/// An idle detached fast-check worktree, removed by the scheduled maintenance sweep alone.
fn fast_worktree(repo: &Path, trees: &Path) -> PathBuf {
    let tree = trees.join("tip-fast");
    let at = tree.to_str().unwrap();
    support::git(repo, &["worktree", "add", "-q", "--detach", at]);
    age_tree(&tree, SystemTime::now() - Duration::from_secs(25 * 3600));
    tree
}

fn reason<'a>(report: &'a HygieneReport, path: &Path) -> Option<&'a str> {
    let row = report.kept.iter().find(|row| row.path == path);
    row.map(|row| row.reason)
}

#[test]
fn a_read_that_reaches_the_first_removal_deadline_keeps_the_tree_and_times_no_removal() {
    let slow = "*/trees/clean *--git-common-dir*";
    let Some(pass) = scheduled(slow, "sleep 60", 12, idle_target) else {
        return;
    };
    let report = &pass.report;
    assert!(pass.spent < Duration::from_secs(30), "{:?}", pass.spent);
    assert!(pass.tree.exists(), "{report:?}");
    assert_eq!(reason(report, &pass.tree), Some("run_budget"), "{report:?}");
    assert_eq!(report.time_to_first_removal, None, "{report:?}");
}

#[test]
fn a_ranking_read_stops_at_the_ranking_deadline_and_discovery_lists_no_further() {
    let slow = "*/main *remote.origin.url*";
    let Some(pass) = scheduled(slow, "sleep 60", 12, idle_target) else {
        return;
    };
    let report = &pass.report;
    assert!(pass.tree.exists(), "{report:?}");
    assert!(report.stage_durations["discovery"] < 4.5, "{report:?}");
    assert_eq!(reason(report, &pass.repo), Some("run_budget"), "{report:?}");
    // The discovery limit is asked first: no later tree of the repository is looked at.
    let clean = pass.tree.parent().unwrap().parent().unwrap();
    assert_eq!(reason(report, clean), None, "{report:?}");
    assert!(report.budget_exhausted);
}

#[test]
fn the_scheduled_maintenance_removal_is_timed() {
    let Some(pass) = scheduled("never", "true", 8, fast_worktree) else {
        return;
    };
    let report = &pass.report;
    assert!(!pass.tree.exists(), "{report:?}");
    let actions = report.summary.actions.join("\n");
    assert!(actions.contains("removed fast-check worktree"), "{actions}");
    assert!(report.time_to_first_removal.is_some(), "{report:?}");
}

#[test]
fn a_slow_scheduled_maintenance_read_keeps_the_tree_as_run_budget() {
    let slow = "*/trees/tip-fast *--git-common-dir*";
    let Some(pass) = scheduled(slow, "sleep 12", 8, fast_worktree) else {
        return;
    };
    let report = &pass.report;
    assert!(pass.spent < Duration::from_secs(18), "{:?}", pass.spent);
    assert!(pass.tree.exists(), "{report:?}");
    let kept = format!(
        "{}: run_budget",
        pass.tree.canonicalize().unwrap().display()
    );
    assert!(report.summary.skipped.contains(&kept), "{report:?}");
    assert!(report.budget_exhausted);
    assert_eq!(report.time_to_first_removal, None, "{report:?}");
}

/// A finished run whose old worktree is the only tree the pass can remove.
fn ended_run(repo: &Path, trees: &Path) -> PathBuf {
    let tree = support::finished_run(repo, &trees.parent().unwrap().join("state"));
    age_tree(&tree, SystemTime::now() - Duration::from_secs(25 * 3600));
    tree
}

#[test]
fn a_finished_run_removal_is_the_timed_first_removal() {
    let Some(pass) = scheduled("never", "true", 30, ended_run) else {
        return;
    };
    let report = &pass.report;
    assert!(!pass.tree.exists(), "{report:?}");
    assert!(report.time_to_first_removal.is_some(), "{report:?}");
}

#[test]
fn a_timed_out_worktree_list_keeps_the_repository_and_the_pass_goes_on() {
    let Some(pass) = scheduled("*/main worktree list*", "sleep 60", 12, idle_target) else {
        return;
    };
    let report = &pass.report;
    assert!(pass.tree.exists(), "{report:?}");
    assert_eq!(reason(report, &pass.repo), Some("run_budget"), "{report:?}");
    assert!(report.budget_exhausted);
}

#[test]
fn a_timed_out_ignored_cache_list_keeps_its_tree_as_run_budget() {
    let slow = "*/trees/dirty ls-files --others --ignored*";
    let Some(pass) = scheduled(slow, "sleep 60", 12, idle_target) else {
        return;
    };
    let report = &pass.report;
    let dirty = pass.repo.parent().unwrap().join("trees/dirty");
    assert_eq!(reason(report, &dirty), Some("run_budget"), "{report:?}");
    assert!(report.budget_exhausted);
}
