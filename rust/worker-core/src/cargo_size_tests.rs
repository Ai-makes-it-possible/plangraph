use super::*;
use std::cell::Cell;

/// The limit of the spec; the numbers here are the spec's, not the module's constants.
const WITHIN: Duration = Duration::from_secs(10);
const SHORT: Duration = Duration::from_millis(200);

fn target_with(bytes: usize) -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().canonicalize().unwrap().join("cargo-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("artifact"), vec![1; bytes]).unwrap();
    (root, target)
}

fn never(_: &Path) {
    panic!("no background measurement expected");
}

/// A walk whose directory read makes no progress.
fn hang(_: &Path) -> io::Result<u64> {
    loop {
        thread::park();
    }
}

fn no_walk(_: &Path) -> io::Result<u64> {
    panic!("no walk expected");
}

fn stored(target: &Path, bytes: u64, age: u64, walk_ms: u64) {
    store(&Measurement {
        path: target.to_path_buf(),
        identity: identity(target).unwrap(),
        bytes,
        measured_at: now() - age,
        walk_ms,
    })
    .unwrap();
}

#[cfg(unix)]
#[test]
fn allocated_blocks_count_once_per_inode_and_links_are_not_followed() {
    use std::os::unix::fs::{symlink, MetadataExt};
    let (_root, target) = target_with(8192);
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("other"), vec![1; 1 << 20]).unwrap();
    symlink(outside.path(), target.join("away")).unwrap();
    let artifact = target.join("artifact");
    fs::hard_link(&artifact, target.join("hard-link")).unwrap();
    fs::hard_link(&artifact, target.join("second-link")).unwrap();
    let sparse = target.join("sparse");
    fs::File::create(&sparse).unwrap().set_len(1 << 30).unwrap();
    let used =
        (fs::metadata(&artifact).unwrap().blocks() + fs::metadata(&sparse).unwrap().blocks()) * 512;

    assert_eq!(size(&target, WITHIN, never).unwrap(), used);
}

#[test]
fn a_missing_target_holds_nothing() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(size(&root.path().join("absent"), WITHIN, never).unwrap(), 0);
}

#[test]
fn a_directory_that_vanishes_during_the_walk_does_not_end_it() {
    let (_root, target) = target_with(8192);
    let gone = target.join("incremental");
    fs::create_dir(&gone).unwrap();

    let bytes = allocated_bytes_seeing(&target, |path| {
        if path == gone {
            fs::remove_dir(&gone).unwrap();
        }
    })
    .unwrap();

    assert!(bytes >= 8192 && !gone.exists(), "{bytes}");
}

#[test]
fn a_reading_that_never_ends_is_answered_from_the_stored_measurement() {
    let (_root, target) = target_with(4096);
    stored(&target, 12345, 5, 10);
    let refreshed = Cell::new(0);
    let started = Instant::now();

    let bytes = size_with(&target, SHORT, hang, |_| refreshed.set(refreshed.get() + 1)).unwrap();

    assert!(started.elapsed() < WITHIN);
    assert_eq!((bytes, refreshed.get()), (12345, 1));
    // The caller did not walk, so it leaves the record to the recorder.
    let row = load(&target).unwrap();
    assert_eq!((row.bytes, row.walk_ms), (12345, 10));
}

#[test]
fn a_reading_that_never_ends_without_a_measurement_is_a_named_refusal() {
    let (_root, target) = target_with(4096);
    let refreshed = Cell::new(false);

    let error = size_with(&target, SHORT, hang, |path| {
        assert_eq!(path, target);
        refreshed.set(true);
    })
    .unwrap_err();

    assert!(error.to_string().contains("not measured yet"), "{error}");
    assert!(refreshed.get());
}

#[test]
fn a_stored_measurement_never_answers_while_the_target_can_be_deleted() {
    for walk_ms in [10, 2_000] {
        let (_root, target) = target_with(4096);
        let _removing = crate::cargo_cache::try_exclusive_lease(&target)
            .unwrap()
            .unwrap();
        stored(&target, u64::MAX, 0, walk_ms);

        let error = size_with(&target, SHORT, hang, |_| {}).unwrap_err();

        assert!(error.to_string().contains("not measured yet"), "{error}");
    }
}

#[test]
fn while_the_target_can_be_deleted_a_walk_of_this_call_answers_and_is_stored() {
    let (_root, target) = target_with(4096);
    let _removing = crate::cargo_cache::try_exclusive_lease(&target)
        .unwrap()
        .unwrap();
    stored(&target, u64::MAX, 0, 2_000);

    let fresh = size(&target, WITHIN, never).unwrap();

    assert!((4096..u64::MAX).contains(&fresh), "{fresh}");
    assert_eq!(load(&target).unwrap().bytes, fresh);
}

#[test]
fn a_live_build_does_not_force_a_walk_of_a_slow_target() {
    let (_root, target) = target_with(4096);
    let building = crate::cargo_cache::try_shared_lease(&target)
        .unwrap()
        .unwrap();
    stored(&target, 7, 5, 2_000);

    assert_eq!(size_with(&target, WITHIN, no_walk, never).unwrap(), 7);
    drop(building);
}

#[test]
fn two_seconds_make_a_target_slow_and_six_hundred_its_measurement_old() {
    let (_root, target) = target_with(4096);
    stored(&target, 7, 5, 1_999);
    assert!(size(&target, WITHIN, never).unwrap() >= 4096);

    stored(&target, 7, 598, 2_000);
    assert_eq!(size_with(&target, WITHIN, no_walk, never).unwrap(), 7);

    stored(&target, 7, 600, 2_000);
    let refreshed = Cell::new(false);
    let bytes = size_with(&target, WITHIN, no_walk, |_| refreshed.set(true)).unwrap();
    assert!(bytes == 7 && refreshed.get());
}

#[test]
fn a_quick_walk_rewrites_the_measurement_after_sixty_seconds() {
    let (_root, target) = target_with(4096);
    stored(&target, 7, 58, 10);
    size(&target, WITHIN, never).unwrap();
    assert_eq!(load(&target).unwrap().bytes, 7);

    stored(&target, 7, 60, 10);
    let bytes = size(&target, WITHIN, never).unwrap();
    assert_eq!(load(&target).unwrap().bytes, bytes);
}

#[cfg(unix)]
#[test]
fn a_replaced_target_drops_the_old_measurement() {
    let (_root, target) = target_with(4096);
    stored(&target, u64::MAX, 0, 2_000);
    // Renaming keeps the old inode in use, so the new directory cannot reuse it.
    fs::rename(&target, target.with_file_name("old")).unwrap();
    fs::create_dir(&target).unwrap();

    assert_eq!(size(&target, WITHIN, never).unwrap(), 0);
}

#[test]
fn a_walk_already_running_is_not_joined_by_a_second_one() {
    let (_root, target) = target_with(4096);
    let lock = sibling(&target, ".plangraph-size").unwrap();
    let running = crate::cargo_cache::try_exclusive_lease(&lock)
        .unwrap()
        .unwrap();
    let error = size_with(&target, SHORT, hang, |_| {}).unwrap_err();
    assert!(
        error.to_string().contains("measurement is running"),
        "{error}"
    );
    record_waiting(&target, Duration::ZERO).unwrap();
    assert!(load(&target).is_none());

    stored(&target, 777, 5, 10);
    assert_eq!(size_with(&target, WITHIN, no_walk, never).unwrap(), 777);
    drop(running);
}

#[test]
fn the_recorder_outwaits_a_caller_that_still_holds_the_lock() {
    let (_root, target) = target_with(4096);
    let lock = sibling(&target, ".plangraph-size").unwrap();
    let abandoned = crate::cargo_cache::try_exclusive_lease(&lock)
        .unwrap()
        .unwrap();
    let leaving = thread::spawn(move || {
        thread::sleep(SHORT);
        drop(abandoned);
    });

    record(&target).unwrap();

    leaving.join().unwrap();
    assert!(load(&target).unwrap().bytes >= 4096);
}

#[test]
fn a_measurement_that_cannot_be_stored_is_reported() {
    let (_root, target) = target_with(4096);
    fs::create_dir(sibling(&target, ".plangraph-size.json").unwrap()).unwrap();

    record(&target).unwrap_err();
    assert!(size(&target, WITHIN, never).unwrap() >= 4096);
    let error = size_with(&target, SHORT, hang, |_| {}).unwrap_err();
    assert!(error.to_string().contains("cannot be stored"), "{error}");
}

#[test]
fn the_scheduled_run_gives_up_at_its_time_limit() {
    let started = Instant::now();

    assert!(!within(started + SHORT, || loop {
        thread::park();
    }));
    assert!(!within(started, || panic!("no time left, no measurement")));
    assert!(within(Instant::now() + WITHIN, || {}));
    record_shared(Instant::now());
    assert!(started.elapsed() < WITHIN);
}

#[test]
fn the_scheduled_run_measures_the_primary_and_its_pool_slots() {
    let (_root, primary) = target_with(4096);
    let slot = crate::cargo_pool::pool_root(&primary)
        .unwrap()
        .join("slot-1");
    fs::create_dir_all(&slot).unwrap();
    fs::write(slot.join("artifact"), vec![1; 8192]).unwrap();

    record_pools(std::slice::from_ref(&primary));

    assert!(load(&primary).unwrap().bytes >= 4096);
    assert!(load(&slot).unwrap().bytes >= 8192);
}

#[cfg(unix)]
#[test]
fn an_unreadable_cache_stays_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let (_root, target) = target_with(16);
    let closed = target.join("closed");
    fs::create_dir(&closed).unwrap();
    let open = fs::metadata(&closed).unwrap().permissions();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let error = size(&target, WITHIN, never).unwrap_err();
    fs::set_permissions(&closed, open).unwrap();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}
