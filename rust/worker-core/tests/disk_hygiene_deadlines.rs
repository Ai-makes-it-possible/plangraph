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

/// Sweep one finished run whose Git call matching `slow` hangs, with `seconds` left of the
/// pass. The checkout is kept as `run_budget`.
fn kept_on_a_timed_out_probe(slow: &str, seconds: u64, old: bool) {
    let tools = tempfile::tempdir().unwrap();
    if !support::isolated_test(|child| support::slow_git(child, tools.path(), slow, "sleep 60")) {
        return;
    }
    let (tmp, repo, _) = support::fixture();
    let root = tmp.path().canonicalize().unwrap();
    let tree = support::finished_run(&repo, &root);
    if old {
        age(&tree);
    }
    let pins = root.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let began = Instant::now();
    let (report, _) = sweep_finished_runs_with_units(
        &root,
        &pins,
        SystemTime::now(),
        began + Duration::from_secs(seconds),
        true,
        |_| Ok(HygieneInventory::default()),
        &[],
        |_| Ok(false),
        &|| true,
    )
    .unwrap();
    // Below the 30 s limit of one call, so a call that ignores the pass deadline fails here.
    let most = Duration::from_secs(seconds.min(30) + 20);
    assert!(began.elapsed() < most, "{report:?}");
    assert!(tree.exists(), "{report:?}");
    let kept = format!("{}: run_budget", tree.display());
    assert!(report.skipped.contains(&kept), "{report:?}");
    assert!(report.budget_exhausted);
}

#[test]
fn a_finished_run_probe_ends_at_the_pass_deadline() {
    kept_on_a_timed_out_probe("*/run-a/worktree *status*", 5, true);
}

#[test]
fn a_timed_out_merge_check_keeps_a_young_checkout_as_run_budget() {
    kept_on_a_timed_out_probe("*merge-base*", 5, false);
}

/// The call runs into its own 30 s limit while the pass has time left.
#[test]
fn a_timed_out_merge_check_never_counts_an_old_checkout_as_not_merged() {
    kept_on_a_timed_out_probe("*merge-base*", 120, true);
}

#[test]
fn the_hard_stop_ends_a_scheduled_run_whose_removal_never_returns() {
    let tools = tempfile::tempdir().unwrap();
    let (tmp, repo, trees) = support::fixture();
    let home = tmp.path().canonicalize().unwrap();
    let state = home.join("state");
    let tree = support::finished_run(&repo, &state);
    age(&tree);
    let pins = home.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let preview = state.join("disk-hygiene-delete-preview.json");
    fs::write(preview, r#"{"paths":[],"would_free_bytes":0}"#).unwrap();
    // The shell's process becomes the run, as the one a unit manager starts.
    let mut command = support::hygiene_command("/bin/sh", &home);
    command.args(["-c", "SYSTEMD_EXEC_PID=$$ exec \"$0\" \"$@\""]);
    command.arg(env!("CARGO_BIN_EXE_pg-disk-hygiene"));
    command.arg("--repo").arg(&repo).arg("--root").arg(&trees);
    command.arg("--pins").arg(&pins).arg("--state").arg(&state);
    command
        .arg("--tmp-root")
        .arg(home.join("scratch"))
        .arg("--apply");
    support::slow_git(&mut command, tools.path(), "*worktree remove*", "sleep 60");
    command.env("PG_DISK_HYGIENE_DELETE", "1");
    command.env("PG_HYGIENE_TEST_PASS_SECS", "6");
    let began = Instant::now();
    let output = support::capture(&mut command);
    assert!(began.elapsed() < Duration::from_secs(25));
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8(output.stdout).unwrap();
    let row: serde_json::Value = serde_json::from_str(printed.lines().last().unwrap()).unwrap();
    assert_eq!(row["hard_stop"], true, "{printed}");
    assert_eq!(row["budget_exhausted"], true);
    assert_eq!(row["stage"], "finished_runs", "{printed}");
    assert!(row["freed_bytes"].is_u64());
    let journal = fs::read_to_string(state.join("disk-hygiene.ndjson")).unwrap();
    let last: serde_json::Value = serde_json::from_str(journal.lines().last().unwrap()).unwrap();
    assert_eq!(last, row);
    // The report file is left to complete passes.
    assert!(!state.join("disk-hygiene.json").exists());
    assert!(tree.exists());
}
