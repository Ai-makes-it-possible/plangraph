use super::*;
use std::cell::Cell;

/// A walk that gets no time, standing for a cache that outlasts the admission window.
const NO_TIME: Duration = Duration::ZERO;
const AMPLE: Duration = Duration::from_secs(60);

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

fn stored(target: &Path, bytes: u64, age: u64, walk_ms: u64) {
    store(&Measurement {
        path: target.to_path_buf(),
        identity: identity(target).unwrap(),
        bytes,
        measured_at: now() - age,
        walk_ms,
    });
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

    assert_eq!(size(&target, AMPLE, never).unwrap(), used);
}

#[test]
fn a_missing_target_holds_nothing() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(
        size(&root.path().join("absent"), NO_TIME, never).unwrap(),
        0
    );
}

#[test]
fn a_build_artifact_that_vanished_before_the_walk_reached_it_counts_nothing() {
    let (_root, target) = target_with(16);
    assert_eq!(allocated_bytes(&target.join("renamed"), None).unwrap(), 0);
}

#[test]
fn a_walk_past_its_budget_is_answered_from_the_stored_measurement() {
    let (_root, target) = target_with(4096);
    stored(&target, 12345, 5, 10);
    let refreshed = Cell::new(0);

    let bytes = size(&target, NO_TIME, |_| refreshed.set(refreshed.get() + 1)).unwrap();

    assert_eq!((bytes, refreshed.get()), (12345, 1));
    // The target is now known to be slow: the next caller does not walk.
    assert_eq!(size(&target, NO_TIME, never).unwrap(), 12345);
}

#[test]
fn a_walk_past_its_budget_without_a_measurement_is_a_named_refusal() {
    let (_root, target) = target_with(4096);
    let refreshed = Cell::new(false);

    let error = size(&target, NO_TIME, |path| {
        assert_eq!(path, target);
        refreshed.set(true);
    })
    .unwrap_err();

    assert!(error.to_string().contains("not measured yet"), "{error}");
    assert!(refreshed.get());
}

#[test]
fn a_slow_target_is_refreshed_once_its_measurement_is_old() {
    let (_root, target) = target_with(4096);
    stored(&target, 7, 5, SLOW_WALK_MS);
    assert_eq!(size(&target, AMPLE, never).unwrap(), 7);

    stored(&target, 7, REFRESH_AFTER_SECS, SLOW_WALK_MS);
    let refreshed = Cell::new(false);
    assert_eq!(size(&target, AMPLE, |_| refreshed.set(true)).unwrap(), 7);
    assert!(refreshed.get());
}

#[cfg(unix)]
#[test]
fn a_replaced_target_drops_the_old_measurement() {
    let (_root, target) = target_with(4096);
    stored(&target, u64::MAX, 0, SLOW_WALK_MS);
    // Renaming keeps the old inode in use, so the new directory cannot reuse it.
    fs::rename(&target, target.with_file_name("old")).unwrap();
    fs::create_dir(&target).unwrap();

    assert_eq!(size(&target, AMPLE, never).unwrap(), 0);
}

#[cfg(unix)]
#[test]
fn a_running_measurement_is_not_started_twice() {
    let (_root, target) = target_with(4096);
    let lock = sibling(&target, ".plangraph-size").unwrap();
    let running = crate::cargo_cache::try_exclusive_lease(&lock)
        .unwrap()
        .unwrap();
    record(&target).unwrap();
    assert!(load(&target).is_none());

    drop(running);
    record(&target).unwrap();
    assert!(load(&target).unwrap().bytes >= 4096);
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
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let error = size(&target, AMPLE, never).unwrap_err();
    // Removing the empty directory afterwards needs only read access.
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}
