//! A native writer run's own cargo target: seeded from an idle slot, never waiting, kept for a
//! resume, swept only when dead.
#![cfg(unix)]
use pg_worker_core::{
    cargo_cache::{try_exclusive_lease, try_shared_lease},
    cargo_pool,
    cargo_run_target::{self, acquire_run_target, run_target_path},
    disk_hygiene::Report,
    disk_runtime::test_support::with_current_process,
};
use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

#[path = "cargo_run_target/idle_sweep.rs"]
mod idle_sweep;

/// Whether the filesystem under `dir` clones files; the seed copies only there.
fn clones(dir: &Path) -> bool {
    let from = dir.join("clone-probe");
    fs::write(&from, "x").unwrap();
    let ok = std::process::Command::new("cp")
        .args(["--reflink=always"])
        .arg(&from)
        .arg(dir.join("clone-probe-copy"))
        .status()
        .is_ok_and(|status| status.success());
    let _ = fs::remove_file(&from);
    let _ = fs::remove_file(dir.join("clone-probe-copy"));
    ok
}

/// The run holds the donor's artifact where files clone, and starts empty where they do not.
fn assert_cloned_or_empty(run: &Path, tmp: &Path) {
    assert_eq!(
        run.join("debug/deps/libdep.rlib").is_file(),
        clones(tmp),
        "a seed is copied only where the filesystem clones"
    );
}

fn warm(slot: &Path) {
    fs::create_dir_all(slot.join("debug/deps")).unwrap();
    fs::write(slot.join("debug/deps/libdep.rlib"), "compiled").unwrap();
}

#[test]
fn scheduled_sweep_preserves_the_lock_for_a_reusable_fast_check_name() {
    use pg_worker_core::cargo_cache::lease_lock_path;

    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let state = tmp.path().join("state");
    fs::create_dir(&state).unwrap();
    let target = run_target_path(&primary, "run-fast-check-fixture").unwrap();
    fs::create_dir(target.parent().unwrap()).unwrap();
    drop(try_exclusive_lease(&target).unwrap().unwrap());

    sweep_at_for_tests(
        &primary,
        Some(&state),
        true,
        SystemTime::now(),
        &mut Report::default(),
    )
    .unwrap();

    assert!(!target.exists());
    assert!(lease_lock_path(&target).unwrap().is_file());
}

/// Sweep the actual targets against the fixture process's cwd and open files.
fn sweep_at_for_tests(
    primary: &Path,
    state: Option<&Path>,
    apply: bool,
    now: SystemTime,
    report: &mut Report,
) -> std::io::Result<u64> {
    with_current_process(|| {
        cargo_run_target::sweep_at_for_tests(primary, state, apply, now, report)
    })
}

#[test]
fn nested_legacy_targets_are_neither_seeded_nor_trimmed_with_the_primary() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("cargo-target");
    let legacy = primary.join("run-12345678");
    warm(&primary);
    warm(&legacy);

    let run = acquire_run_target(&primary, "run-current", 8).unwrap();
    assert_cloned_or_empty(&run.path, tmp.path());
    assert!(!run.path.join("run-12345678").exists());
    cargo_pool::enforce_pool_cap(
        &primary,
        std::slice::from_ref(&primary),
        0,
        true,
        &mut Report::default(),
    )
    .unwrap();
    assert!(legacy.join("debug/deps/libdep.rlib").is_file());
    assert!(!primary.join("debug/deps/libdep.rlib").exists());
}

/// Acquiring the checkout's Cargo lease leaves its Git status clean.
#[test]
fn cargo_lease_does_not_dirty_a_fresh_checkout() {
    let checkout = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(checkout.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "-q"]);
    fs::write(
        checkout.path().join(".gitignore"),
        include_str!("../../../.gitignore"),
    )
    .unwrap();
    let rust = checkout.path().join("rust");
    fs::create_dir(&rust).unwrap();
    git(&["add", ".gitignore"]);
    git(&["commit", "-qm", "fixture checkout"]);

    let target = rust.join("target");
    let _lease = try_exclusive_lease(&target).unwrap().unwrap();
    assert!(rust.join("target.plangraph-lock").is_file());
    assert_eq!(git(&["status", "--porcelain", "--untracked-files=all"]), "");
}

#[test]
fn a_run_target_is_seeded_from_an_idle_slot_and_cold_without_one() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    warm(&primary);
    let seeded = acquire_run_target(&primary, "run-a", u64::MAX).unwrap();
    assert_cloned_or_empty(&seeded.path, tmp.path());
    assert!(
        primary.join("debug/deps/libdep.rlib").exists(),
        "the seed stays"
    );
    let cold_root = tempfile::tempdir().unwrap();
    let cold = acquire_run_target(&cold_root.path().join("target"), "run-a", u64::MAX).unwrap();
    assert!(
        cold.path.is_dir() && fs::read_dir(&cold.path).unwrap().count() == 1,
        "only the stamp"
    );
    let small = acquire_run_target(&primary, "run-b", 0).unwrap();
    assert!(
        !small.path.join("debug").exists(),
        "a seed over the disk budget is skipped"
    );
}

#[test]
fn the_seed_copy_skips_a_source_whose_lease_or_cargo_lock_is_held() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    warm(&primary);
    {
        let _held = try_exclusive_lease(&primary).unwrap().unwrap();
        let run = acquire_run_target(&primary, "run-leased", u64::MAX).unwrap();
        assert!(
            !run.path.join("debug").exists(),
            "a leased source is not copied"
        );
    }
    use std::os::fd::AsRawFd;
    fs::write(primary.join("debug/.cargo-lock"), "").unwrap();
    let lock = fs::File::open(primary.join("debug/.cargo-lock")).unwrap();
    assert_eq!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let run = acquire_run_target(&primary, "run-cargo-locked", u64::MAX).unwrap();
    assert!(
        !run.path.join("debug").exists(),
        "a source under a cargo build is not copied"
    );
    // Unlock explicitly: a concurrent fork may briefly share the descriptor, so a close alone can
    // leave the flock held.
    unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_UN) };
    drop(lock);
    let run = acquire_run_target(&primary, "run-free", u64::MAX).unwrap();
    assert_cloned_or_empty(&run.path, tmp.path());
}

/// A primary-target seed and legacy spawn may hold shared leases at the same time.
#[test]
fn seed_is_compatible_with_a_shared_primary_lease() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    warm(&primary);
    let _spawn = try_shared_lease(&primary).unwrap().unwrap();

    let run = acquire_run_target(&primary, "run-shared", u64::MAX).unwrap();
    assert_cloned_or_empty(&run.path, tmp.path());
}

/// A new run takes an idle pool slot itself: same files, no copy, and the slot leaves the pool.
#[test]
fn a_new_run_takes_an_idle_pool_slot_itself_without_copying() {
    use std::os::unix::fs::MetadataExt;
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let slot = cargo_pool::pool_root(&primary).unwrap().join("slot-2");
    warm(&slot);
    let inode = fs::metadata(slot.join("debug/deps/libdep.rlib"))
        .unwrap()
        .ino();

    let run = acquire_run_target(&primary, "run-adopt", u64::MAX).unwrap();
    assert_eq!(
        fs::metadata(run.path.join("debug/deps/libdep.rlib"))
            .unwrap()
            .ino(),
        inode,
        "the same file, not a copy"
    );
    assert!(!slot.exists(), "the slot left the pool");
}

/// The reserved check slot stays in the pool: a run never renames it away.
#[test]
fn a_new_run_never_takes_the_reserved_check_slot() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let slot = cargo_pool::pool_root(&primary).unwrap().join("slot-1");
    warm(&slot);
    let _run = acquire_run_target(&primary, "run-keeps-check", u64::MAX).unwrap();
    assert!(slot.join("debug/deps/libdep.rlib").is_file());
}

/// A leased pool slot stays where it is, and the run starts with an empty folder.
#[test]
fn a_leased_pool_slot_is_not_taken_and_an_empty_pool_gives_an_empty_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let slot = cargo_pool::pool_root(&primary).unwrap().join("slot-2");
    warm(&slot);
    let _held = try_exclusive_lease(&slot).unwrap().unwrap();
    let run = acquire_run_target(&primary, "run-busy", u64::MAX).unwrap();
    assert!(slot.join("debug/deps/libdep.rlib").is_file());
    assert!(
        !run.path.join("debug").exists(),
        "no copy, no borrowed slot"
    );
}

/// A large warm target is skipped even when a single run can afford to copy it.
#[test]
fn seed_caps_the_bytes_copied_per_run() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    warm(&primary);
    fs::File::create(primary.join("debug/deps/oversized.rlib"))
        .unwrap()
        .set_len(5 << 30)
        .unwrap();

    let run = acquire_run_target(&primary, "run-oversized", u64::MAX).unwrap();
    assert!(!run.path.join("debug").exists());
}

#[test]
fn two_runs_get_two_targets_and_a_resume_reuses_its_own() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let a = acquire_run_target(&primary, "run-one", u64::MAX).unwrap();
    let b = acquire_run_target(&primary, "run-two", u64::MAX).unwrap();
    assert_ne!(a.path, b.path);
    assert!(
        acquire_run_target(&primary, "run-one", u64::MAX).is_err(),
        "held by a live run"
    );
    fs::write(a.path.join("kept"), "x").unwrap();
    let path = a.path.clone();
    drop(a);
    let again = acquire_run_target(&primary, "run-one", u64::MAX).unwrap();
    assert_eq!(again.path, path);
    assert!(path.join("kept").exists());
    assert_eq!(path, run_target_path(&primary, "run-one").unwrap());
    let (_, record) = cargo_pool::slot_lease(&primary, &path).unwrap().unwrap();
    assert_eq!(
        record.run_id, "run-one",
        "a fast check finds its run's target as a leased slot"
    );
    assert_eq!(cargo_pool::busy_slots(&primary).unwrap(), 2);
    assert!(with_current_process(|| cargo_run_target::reclaim_run_target(again)).unwrap());
    assert!(!path.exists());
}

/// The terminal run's lease cannot prove that an independent reader has closed its files.
#[cfg(target_os = "linux")]
#[test]
fn terminal_run_keeps_its_target_while_a_file_is_open() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let private = tmp.path().join("private");
    pg_worker_core::run::record_io::ensure_private_dir(&private).unwrap();
    let primary = private.join("target");
    let state = tmp.path().join("state");
    let reclaim = |lease| {
        with_current_process(|| cargo_run_target::reclaim_run_target_for(lease, None, Some(&state)))
            .unwrap()
    };
    let lease = acquire_run_target(&primary, "run-reader", 0).unwrap();
    let target = lease.path.clone();
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o700
    );
    fs::create_dir(target.join("debug")).unwrap();
    fs::write(target.join("debug/.cargo-lock"), []).unwrap();
    let open = fs::File::create(target.join("build-output")).unwrap();
    assert!(!reclaim(lease));
    assert!(target.is_dir());
    drop(open);
    let lease = acquire_run_target(&primary, "run-reader", 0).unwrap();
    assert!(reclaim(lease));
    assert!(!target.exists());
}

#[test]
fn sweep_reclaims_abandoned_seed_copies_and_keeps_the_held_one() {
    let temp = tempfile::tempdir().unwrap();
    let primary = temp.path().join("target");
    let pool = cargo_pool::pool_root(&primary).unwrap();
    let abandoned = pool.join(".seed-123.tmp");
    let busy = pool.join(".seed-fixture.tmp");
    pg_worker_core::run::record_io::ensure_private_dir(&abandoned).unwrap();
    pg_worker_core::run::record_io::ensure_private_dir(&busy).unwrap();
    warm(&abandoned);
    warm(&busy);
    let active = try_exclusive_lease(&busy).unwrap().unwrap();
    let state = temp.path().join("state");
    fs::create_dir(&state).unwrap();
    let later = SystemTime::now() + Duration::from_secs(2 * 3600);
    let mut report = Report::default();
    sweep_at_for_tests(&primary, Some(&state), true, later, &mut report).unwrap();
    assert!(!abandoned.exists(), "{report:?}");
    assert!(busy.exists());
    drop(active);
    sweep_at_for_tests(&primary, Some(&state), true, later, &mut report).unwrap();
    assert!(!busy.exists(), "{report:?}");
}

#[test]
fn the_sweep_keeps_a_live_runs_target_and_removes_a_dead_ones() {
    idle_sweep::check();
}

#[test]
fn a_touched_target_keeps_its_warm_cache_past_the_idle_grace() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let kept = acquire_run_target(&primary, "run-kept", u64::MAX).unwrap();
    let lost = acquire_run_target(&primary, "run-lost", u64::MAX).unwrap();
    let (kept_path, lost_path) = (kept.path.clone(), lost.path.clone());
    drop(kept);
    drop(lost);
    let old = SystemTime::now() - Duration::from_secs(5 * 24 * 3600);
    for path in [&kept_path, &lost_path] {
        let stamp = fs::File::options()
            .write(true)
            .open(path.join(".pg-run-used"))
            .unwrap();
        stamp.set_modified(old).unwrap();
    }
    pg_worker_core::cargo_run_target::touch_run_target(&kept_path);
    let mut report = Report::default();
    sweep_at_for_tests(&primary, None, true, SystemTime::now(), &mut report).unwrap();
    assert!(
        lost_path.exists(),
        "a sweep without run state keeps the target"
    );
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    sweep_at_for_tests(&primary, Some(&state), true, SystemTime::now(), &mut report).unwrap();
    assert!(kept_path.exists(), "a target used this turn stays");
    assert!(!lost_path.exists(), "an idle one goes");
}

/// Pool enforcement must preserve an unlocked live target, including the legacy short name.
#[test]
fn an_old_short_target_survives_sweep_between_turns() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let state = tmp.path().join("state");
    let run = acquire_run_target(&primary, "run-12345678", 0).unwrap();
    let target = run.path.clone();
    fs::write(target.join("compiled"), "warm").unwrap();
    drop(run);
    let record = state
        .join("runs/run-12345678abcdef000000000000000000")
        .join("record.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, r#"{"run_kind":"native-codex","status":"waiting"}"#).unwrap();
    let now = SystemTime::now() + Duration::from_secs(7 * 86_400);
    let mut report = Report::default();

    sweep_at_for_tests(&primary, Some(&state), true, now, &mut report).unwrap();
    let turn_two = acquire_run_target(&primary, "run-12345678", 0).unwrap();
    assert_eq!(
        fs::read_to_string(turn_two.path.join("compiled")).unwrap(),
        "warm"
    );
}

/// A terminal record still owns its protected repository's target.
#[test]
fn terminal_protected_run_keeps_its_external_cargo_target() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let state = tmp.path().join("state");
    let repo = tmp.path().join("basic-analysis");
    fs::create_dir(&repo).unwrap();
    let state_run = state.join("runs/run-protected");
    fs::create_dir_all(&state_run).unwrap();
    fs::write(
        state_run.join("record.json"),
        serde_json::to_vec(&serde_json::json!({"status":"completed","repo":repo})).unwrap(),
    )
    .unwrap();
    let lease = acquire_run_target(&primary, "run-protected", 0).unwrap();
    let target = lease.path.clone();
    warm(&target);
    drop(lease);
    let now = SystemTime::now() + Duration::from_secs(7 * 86_400);
    for apply in [false, true] {
        let mut report = Report::default();
        sweep_at_for_tests(&primary, Some(&state), apply, now, &mut report).unwrap();
        assert!(target.join("debug/deps/libdep.rlib").is_file());
        assert!(report.actions.is_empty());
        assert!(report
            .skipped
            .iter()
            .any(|line| line.contains("protected project")));
    }
}

/// Dry-run and apply agree on a removable target, with one journal entry naming its owner.
#[test]
fn dead_target_cleanup_journals_actual_removal() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let state = tmp.path().join("state");
    let repo = tmp.path().join("fixture-project");
    let run = state.join("runs/run-journal");
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("record.json"),
        serde_json::to_vec(&serde_json::json!({"status":"completed","repo":repo})).unwrap(),
    )
    .unwrap();
    let lease = acquire_run_target(&primary, "run-journal", 0).unwrap();
    let target = lease.path.clone();
    drop(lease);
    let now = SystemTime::now() + Duration::from_secs(7 * 86_400);
    let log = state.join("cleanup.ndjson");
    for apply in [false, true] {
        let mut report = Report::default();
        sweep_at_for_tests(&primary, Some(&state), apply, now, &mut report).unwrap();
        assert_eq!(target.exists(), !apply);
        assert!(
            report
                .actions
                .iter()
                .any(|line| line.contains(target.to_str().unwrap())),
            "{report:?}"
        );
        assert_eq!(log.exists(), apply);
    }
    let lines = fs::read_to_string(log).unwrap();
    let rows: Vec<serde_json::Value> = lines
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let removed = rows.iter().find(|row| row["event"] == "removed").unwrap();
    assert_eq!(removed["path"], target.to_str().unwrap());
    assert_eq!(removed["repo"], repo.to_str().unwrap());
    assert_eq!(removed["rule"], "dead-run-cargo-target");
    assert!(removed["time"].as_str().is_some());
}

/// An abandoned target with a durable cancellation can be reclaimed on the first sweep.
#[test]
fn a_cancelled_run_target_is_reclaimed_without_the_warm_cache_grace() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let state = tmp.path().join("state");
    let cancelled = acquire_run_target(&primary, "run-cancelled", 0).unwrap();
    let target = cancelled.path.clone();
    warm(&target);
    let active = acquire_run_target(&primary, "run-active", 0).unwrap();
    let record = state.join("runs/run-cancelled");
    fs::create_dir_all(&record).unwrap();
    fs::write(
        record.join("record.json"),
        r#"{"status":"cancelled","ended":123,"survivors":[]}"#,
    )
    .unwrap();

    let mut report = Report::default();
    sweep_at_for_tests(&primary, Some(&state), true, SystemTime::now(), &mut report).unwrap();
    assert!(
        target.exists(),
        "a lock defeats even a cancellation receipt"
    );
    drop(cancelled);
    let bytes =
        sweep_at_for_tests(&primary, Some(&state), true, SystemTime::now(), &mut report).unwrap();
    assert!(bytes > 0);
    assert!(!target.exists(), "a cancelled run no longer owns its cache");
    assert!(
        active.path.exists(),
        "an unrelated build retains its own cache"
    );
}

/// Private writer targets share the pool budget: finished ones go oldest first, leased ones stay.
#[test]
fn trim_frees_the_oldest_finished_targets_down_to_the_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("target");
    let state = tmp.path().join("state");
    let mut paths = Vec::new();
    let mut held = None;
    for id in ["run-old", "run-new", "run-held"] {
        let slot = acquire_run_target(&primary, id, u64::MAX).unwrap();
        warm(&slot.path);
        fs::write(slot.path.join("debug/deps/blob"), vec![0u8; 1 << 20]).unwrap();
        paths.push(slot.path.clone());
        let dir = state.join("runs").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("record.json"), r#"{"status":"failed"}"#).unwrap();
        if id == "run-held" {
            held = Some(slot);
        }
    }
    let past = |path: &Path, secs: u64| {
        fs::File::options()
            .write(true)
            .open(path.join(".pg-run-used"))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(secs))
            .unwrap();
    };
    let day = 24 * 3600;
    past(&paths[0], day + 7200);
    past(&paths[1], day + 3600);
    past(&paths[2], day + 9000);
    let mut report = Report::default();
    let none =
        cargo_run_target::trim_run_targets(&primary, Some(&state), true, u64::MAX, &mut report)
            .unwrap();
    assert_eq!(none, 0, "a pool inside its budget loses nothing");
    assert!(paths.iter().all(|path| path.exists()));
    let freed = cargo_run_target::trim_run_targets(
        &primary,
        Some(&state),
        true,
        (2 << 20) + (100 << 10),
        &mut report,
    )
    .unwrap();
    assert!(freed >= 1 << 20, "{freed} {report:?}");
    assert!(!paths[0].exists(), "the oldest finished target goes first");
    assert!(paths[1].exists(), "the newer one fits the budget");
    assert!(paths[2].exists(), "a held lease is never trimmed");
    past(&paths[1], 3600);
    let young =
        cargo_run_target::trim_run_targets(&primary, Some(&state), true, 0, &mut report).unwrap();
    assert_eq!(young, 0, "a target inside its idle grace is never trimmed");
    assert!(paths[1].exists());
    drop(held);
}
