use super::*;
use std::time::Instant;

/// The numbers here are the spec's, not the module's constants.
const WITHIN: Duration = Duration::from_secs(10);
const SHORT: Duration = Duration::from_millis(200);

/// A scratch root holding `state` and a target with `bytes` of artifact.
fn target_with(bytes: usize) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let canonical = root.path().canonicalize().unwrap();
    let target = canonical.join("cargo-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("artifact"), vec![1; bytes]).unwrap();
    (root, canonical.join("state"), target)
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

/// The answer a probe gets: the stored path, which never walks.
fn probe(state: &Path, target: &Path) -> Reading {
    size_with(state, target, WITHIN, no_walk).unwrap()
}

/// Hold the lease a trim or a deletion holds.
fn removing(target: &Path) -> crate::cargo_cache::ExclusiveLease {
    crate::cargo_cache::try_exclusive_lease(target)
        .unwrap()
        .unwrap()
}

fn stored_bytes(state: &Path, target: &Path) -> u64 {
    match probe(state, target) {
        Reading::Stored { bytes, .. } => bytes,
        other => panic!("{other:?}"),
    }
}

/// Make the stored measurement of `target` `age` seconds old.
fn age_by(state: &Path, target: &Path, age: u64) {
    let file = record(state, target);
    let mut row: Measurement = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    row.measured_at = now() - age;
    fs::write(file, serde_json::to_vec(&row).unwrap()).unwrap();
}

#[cfg(unix)]
#[test]
fn allocated_blocks_count_once_per_inode_and_links_are_not_followed() {
    use std::os::unix::fs::{symlink, MetadataExt};
    let (_root, _state, target) = target_with(8192);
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

    assert_eq!(allocated_bytes(&target).unwrap(), used);
}

#[test]
fn a_missing_target_holds_nothing() {
    let root = tempfile::tempdir().unwrap();
    let absent = root.path().join("absent");
    assert_eq!(size(root.path(), &absent, WITHIN).unwrap(), Reading::Absent);
}

#[test]
fn a_directory_that_vanishes_during_the_walk_does_not_end_it() {
    let (_root, _state, target) = target_with(8192);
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
fn a_stored_measurement_answers_with_its_age_until_it_is_an_hour_old() {
    let (_root, state, target) = target_with(4096);
    let _building = crate::cargo_cache::try_shared_lease(&target)
        .unwrap()
        .unwrap();
    store(&state, &target, 7, SystemTime::now()).unwrap();
    age_by(&state, &target, 3590);

    let Reading::Stored { bytes, age } = probe(&state, &target) else {
        panic!("a stored measurement answers");
    };
    assert!(bytes == 7 && (3590..3600).contains(&age), "{age}");

    age_by(&state, &target, 3602);
    assert_eq!(probe(&state, &target), Reading::Unmeasured);
}

#[test]
fn a_probe_without_a_usable_record_is_unmeasured_and_writes_nothing() {
    let (_root, state, target) = target_with(4096);
    assert_eq!(probe(&state, &target), Reading::Unmeasured);
    assert!(!state.exists());

    store(&state, &target, 7, SystemTime::now()).unwrap();
    fs::write(record(&state, &target), b"not a record").unwrap();
    assert_eq!(probe(&state, &target), Reading::Unmeasured);
}

#[test]
fn a_measurement_started_earlier_does_not_replace_a_later_one() {
    let (_root, state, target) = target_with(16);
    let earlier = SystemTime::now() - Duration::from_secs(60);
    store(&state, &target, 7, SystemTime::now()).unwrap();

    store(&state, &target, 9, earlier).unwrap();
    assert_eq!(stored_bytes(&state, &target), 7);

    store(&state, &target, 9, SystemTime::now()).unwrap();
    assert_eq!(stored_bytes(&state, &target), 9);
}

#[cfg(unix)]
#[test]
fn a_replaced_target_drops_the_old_measurement() {
    let (_root, state, target) = target_with(4096);
    store(&state, &target, u64::MAX, SystemTime::now()).unwrap();
    // Renaming keeps the old inode in use, so the new directory cannot reuse it.
    fs::rename(&target, target.with_file_name("old")).unwrap();
    fs::create_dir(&target).unwrap();

    assert_eq!(probe(&state, &target), Reading::Unmeasured);
}

#[test]
fn while_the_target_can_be_deleted_a_walk_of_this_call_answers_and_is_stored() {
    let (_root, state, target) = target_with(4096);
    store(&state, &target, u64::MAX, SystemTime::now()).unwrap();
    let removing = removing(&target);

    let Reading::Walked(bytes) = size(&state, &target, WITHIN).unwrap() else {
        panic!("a walk answers");
    };

    drop(removing);
    assert!((4096..u64::MAX).contains(&bytes), "{bytes}");
    assert_eq!(stored_bytes(&state, &target), bytes);
}

#[test]
fn a_walk_that_never_ends_or_fails_deletes_nothing() {
    let (_root, state, target) = target_with(4096);
    store(&state, &target, u64::MAX, SystemTime::now()).unwrap();
    let _removing = removing(&target);
    let started = Instant::now();

    let error = size_with(&state, &target, SHORT, hang).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(error.to_string().contains("nothing is deleted"), "{error}");
    assert!(started.elapsed() < WITHIN);

    let denied = |_: &Path| Err(io::ErrorKind::PermissionDenied.into());
    let error = size_with(&state, &target, WITHIN, denied).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("nothing is deleted"), "{error}");
}

#[test]
fn a_walk_whose_result_cannot_be_stored_still_decides_the_trim() {
    let (_root, state, target) = target_with(4096);
    fs::write(&state, b"a file where the state folder belongs").unwrap();
    let _removing = removing(&target);

    let reading = size(&state, &target, WITHIN).unwrap();

    assert!(
        matches!(reading, Reading::Walked(bytes) if bytes >= 4096),
        "{reading:?}"
    );
}

/// The disk hygiene pass is one of the two steps that store what admission reads.
#[cfg(target_os = "linux")]
#[test]
fn the_hygiene_pass_stores_the_size_of_the_shared_targets_it_measures() {
    let (_root, state, target) = target_with(4096);
    fs::write(
        target.join("CACHEDIR.TAG"),
        crate::shared_target::CACHEDIR_SIGNATURE,
    )
    .unwrap();
    let slot = crate::cargo_pool::pool_root(&target)
        .unwrap()
        .join("slot-1");
    fs::create_dir_all(&slot).unwrap();
    fs::write(
        slot.join("CACHEDIR.TAG"),
        crate::shared_target::CACHEDIR_SIGNATURE,
    )
    .unwrap();
    let mut report = crate::disk_hygiene::HygieneReport::new(Duration::ZERO, false);

    crate::disk_watermark::record_configured(
        &state,
        [],
        std::slice::from_ref(&target),
        &[],
        &mut report,
        || true,
    );

    assert!(stored_bytes(&state, &target) >= 4096);
    assert!(stored_bytes(&state, &slot) > 0);
}

#[cfg(unix)]
#[test]
fn an_unreadable_cache_stays_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let (_root, _state, target) = target_with(16);
    let closed = target.join("closed");
    fs::create_dir(&closed).unwrap();
    let open = fs::metadata(&closed).unwrap().permissions();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let error = allocated_bytes(&target).unwrap_err();
    fs::set_permissions(&closed, open).unwrap();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}
