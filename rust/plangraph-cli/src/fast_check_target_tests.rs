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

/// A selector check that runs in a checkout on a held drive is refused, though its target and
/// temp folder lie on drives that are not held.
#[cfg(target_os = "linux")]
#[test]
fn a_selector_check_in_a_checkout_on_a_held_drive_is_refused() {
    use pg_worker_core::disk_pressure::{record, Limits};
    use std::os::unix::fs::MetadataExt;
    const ROOT: &str = "PG_TEST_FAST_CHECK_HELD_CHECKOUT";
    const GB: u64 = 1_000_000_000;
    if let Some(root) = std::env::var_os(ROOT) {
        let root = PathBuf::from(root);
        let head = pg_worker_core::git::git(&root, &["rev-parse", "HEAD"]).unwrap();
        let refused = super::super::owned::run_at(&root, &[], &head, None, None).unwrap_err();
        assert!(refused.contains("build hold on device"), "{refused}");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir_in("/dev/shm").unwrap();
    let held = checkout.path().metadata().unwrap().dev();
    assert_ne!(held, temp.path().metadata().unwrap().dev());
    let selector = checkout.path().join(super::super::gate::SELECTOR);
    std::fs::create_dir_all(selector.parent().unwrap()).unwrap();
    std::fs::write(selector, "").unwrap();
    for args in [
        &["init", "-q"][..],
        &["add", "."],
        &["commit", "-qm", "selector"],
    ] {
        let output = pg_worker_core::git_test_support::command(checkout.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    let state = temp.path().join("state");
    record(
        &state,
        100,
        [(held, 4 * GB)].into(),
        Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap(),
    )
    .unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    build_host::configure(&mut command, temp.path(), "hold-fixture", None);
    let output = command
        .args([
            "--exact",
            "fast_checks::target::tests::a_selector_check_in_a_checkout_on_a_held_drive_is_refused",
        ])
        .env(ROOT, checkout.path())
        .env("PLANGRAPH_SPAWN_STATE", &state)
        .env("TMPDIR", temp.path())
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .env_remove(pg_worker_core::host_profile::BUILD_POLICY)
        .env_remove(cargo_build_target::PIN_ENV)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}
