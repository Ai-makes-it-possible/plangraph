use super::*;

#[cfg(unix)]
#[test]
fn wait_for_pool_slot_times_out_if_every_lease_stays_busy() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("cargo-target");
    let _lease = cargo_pool::acquire_slot(&primary, 1, "busy", None).unwrap();
    let timeout = Duration::from_millis(25);
    let start = Instant::now();

    let error = acquire_slot_with_wait(&primary, 1, "waiting-run", timeout, &None).unwrap_err();

    assert!(start.elapsed() >= timeout);
    assert!(error.contains("all 1 cargo pool slots are busy"), "{error}");
    assert!(error.contains("timed out"), "{error}");
}

#[cfg(unix)]
#[test]
fn busy_pool_message_names_each_holder() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("cargo-target");
    let _lease = cargo_pool::acquire_slot(&primary, 1, "holder-run", None).unwrap();
    let error =
        acquire_slot_with_wait(&primary, 1, "waiting-run", Duration::from_millis(25), &None)
            .unwrap_err();
    assert!(error.starts_with(POOL_BUSY), "{error}");
    assert!(error.contains("held by holder-run pid="), "{error}");
}

/// An outer check that holds its slot exclusively passes it down: the child takes no lock of
/// its own, so it cannot wait on its parent.
#[cfg(unix)]
#[test]
fn a_child_of_the_slot_holder_borrows_the_slot_without_a_lock_of_its_own() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("cargo-target");
    let lease = cargo_pool::acquire_slot(&primary, 1, "holder-run", None).unwrap();
    let (named, holder) = (lease.path.clone(), std::process::id());

    let borrowed = Held::inherited_from(&primary, &named, holder).unwrap();
    assert!(borrowed._lease.is_none());
    assert_eq!(borrowed.run_id, "holder-run");

    let stranger = Held::inherited_from(&primary, &named, holder + 1).unwrap_err();
    assert!(stranger.contains("not held by the parent"), "{stranger}");
    drop(lease);
    let released = Held::inherited_from(&primary, &named, holder).unwrap_err();
    assert!(released.contains("names no leased slot"), "{released}");
}

#[cfg(target_os = "linux")]
#[test]
fn writer_check_only_borrows_from_its_holder() {
    const PRIMARY: &str = "PG_TEST_WRITER_SLOT_PRIMARY";
    const EXPECT: &str = "PG_TEST_WRITER_SLOT_EXPECT";
    if let Some(primary) = std::env::var_os(PRIMARY) {
        let slot = Held::from_writer(Path::new(&primary), None).unwrap();
        assert_eq!(slot.is_some(), std::env::var_os(EXPECT).is_some());
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("cargo-target");
    let lease =
        pg_worker_core::cargo_run_target::acquire_run_target(&primary, "run-owner", 0).unwrap();
    let command = |command: &mut std::process::Command| {
        cargo_pool::configure_writer_slot(command, &lease.path);
        command.env(PRIMARY, &primary).env_remove(EXPECT);
    };
    let executable = std::env::current_exe().unwrap();
    let name = "fast_checks::target::tests::writer_check_only_borrows_from_its_holder";
    let mut child = std::process::Command::new(&executable);
    command(&mut child);
    let output = child
        .args(["--exact", name])
        .env(EXPECT, "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));

    let mut unrelated = std::process::Command::new("sh");
    command(&mut unrelated);
    let output = unrelated
        .env_remove(super::super::owned::RESULTS_ENV)
        .args(["-c", "\"$1\" --exact \"$2\"; exit $?", "sh"])
        .arg(executable)
        .arg(name)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[test]
fn slot_wait_for_a_busy_pool_defaults_to_900_seconds() {
    for (value, seconds) in [
        (None, 900),
        (Some("0"), 0),
        (Some("45"), 45),
        (Some("7200"), 7200),
    ] {
        assert_eq!(slot_wait(value), Ok(Duration::from_secs(seconds)));
    }
    for invalid in ["x", "-1", "+1", "1.5", "7201", "18446744073709551615"] {
        assert_eq!(
            slot_wait(Some(invalid)).unwrap_err(),
            "PG_FAST_CHECK_SLOT_WAIT_S must be whole seconds from 0 to 7200"
        );
    }
}

#[cfg(unix)]
#[test]
fn resolve_cargo_target_waits_when_all_pool_slots_are_busy() {
    use std::{sync::mpsc, thread};

    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("wt");
    std::fs::create_dir_all(&worktree).unwrap();
    let primary = tmp.path().join("cache/cargo-target");
    let count = cargo_pool::configured_slot_count(&primary);
    let mut leases: Vec<_> = (0..count)
        .map(|i| cargo_pool::acquire_slot(&primary, count, &format!("busy-{i}"), None).unwrap())
        .collect();
    let released = leases.last().unwrap().path.clone();
    let (tx, rx) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(|| {
            let _ = tx.send(resolve_cargo_target(
                &worktree,
                &primary,
                "waiting-run",
                TEST_WAIT,
                &None,
            ));
        });
        let early = rx.recv_timeout(Duration::from_millis(150));
        drop(leases.pop());
        assert!(matches!(early, Err(mpsc::RecvTimeoutError::Timeout)));
        let lease = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(lease.path, released);
    });
}

#[test]
fn a_pool_of_one_slot_is_refused_busy_at_once() {
    let start = Instant::now();
    let error = refuse_without_check_slot(1).unwrap_err();
    assert!(error.starts_with(POOL_BUSY), "{error}");
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(refuse_without_check_slot(2).is_ok());
}
