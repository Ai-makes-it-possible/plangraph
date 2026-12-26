use super::*;
use crate::run::record_io::{staged, synced};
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

/// Publish `bytes` as a hygiene walk of `target` would.
fn store(state: &Path, target: &Path, bytes: u64) {
    publish_walking(state, target, &|| true, move |_| Ok(bytes)).unwrap();
}

/// Make the stored measurement of `target` `age` seconds old.
fn age_by(state: &Path, target: &Path, age: u64) {
    let file = record(state, target);
    let mut row: Record = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    row.size.as_mut().unwrap().measured_at = now() - age * 1_000_000_000;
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

    let bytes = allocated_bytes_seeing(&target, &|| true, |path| {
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
    store(&state, &target, 7);
    age_by(&state, &target, 3590);

    let Reading::Stored { bytes, age } = probe(&state, &target) else {
        panic!("a stored measurement answers");
    };
    assert!(bytes == 7 && (3590..3600).contains(&age), "{age}");

    age_by(&state, &target, 3602);
    assert_eq!(probe(&state, &target), Reading::Unmeasured);
}

#[test]
fn a_walk_overtaken_by_a_deletion_replacement_or_deadline_is_not_stored() {
    let (_root, state, target) = target_with(16);
    store(&state, &target, 7);

    publish_walking(&state, &target, &|| true, |root| {
        reset(&state, &root.join("artifact"), None)?;
        Ok(9)
    })
    .unwrap();
    assert_eq!(probe(&state, &target), Reading::Unmeasured);

    store(&state, &target, 11);
    let expired = std::cell::Cell::new(false);
    let late = publish_walking(&state, &target, &|| !expired.get(), |_| {
        expired.set(true);
        Ok(9)
    });
    assert_eq!(late.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(stored_bytes(&state, &target), 11);

    // The walk of the replaced directory must not overwrite the reading of its replacement.
    publish_walking(&state, &target, &|| true, |root| {
        // Renaming keeps the old inode in use, so the new directory cannot reuse it.
        fs::rename(root, root.with_file_name("old"))?;
        fs::create_dir(root)?;
        store(&state, root, 13);
        Ok(9)
    })
    .unwrap();
    assert_eq!(stored_bytes(&state, &target), 13);

    fs::rename(&target, target.with_file_name("older")).unwrap();
    fs::create_dir(&target).unwrap();
    assert_eq!(probe(&state, &target), Reading::Unmeasured);
}

#[test]
fn a_removal_records_its_reset_before_it_deletes_or_deletes_nothing() {
    let (_root, state, target) = target_with(16);
    store(&state, &target, 7);
    let remove = |operation: &dyn Fn() -> io::Result<()>| {
        let path = target.join("artifact");
        crate::cleanup_policy::remove(&path, None, Some(&state), "test", operation)
    };

    let held = removing(&record(&state, &target));
    let refused = remove(&|| panic!("deleted without a recorded reset")).unwrap_err();
    assert!(refused.to_string().contains("not reset"), "{refused}");
    let lease = removing(&target);
    let refused = size_with(&state, &target, WITHIN, no_walk).unwrap_err();
    assert!(refused.to_string().contains("not reset"), "{refused}");
    drop((held, lease));
    assert_eq!(stored_bytes(&state, &target), 7);

    let failed = remove(&|| {
        assert_eq!(probe(&state, &target), Reading::Unmeasured);
        Err(io::ErrorKind::PermissionDenied.into())
    });
    assert!(failed.is_err());
    assert_eq!(probe(&state, &target), Reading::Unmeasured);
}

#[test]
fn a_walk_that_never_ends_or_fails_deletes_nothing() {
    let (_root, state, target) = target_with(4096);
    store(&state, &target, u64::MAX);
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

/// The disk hygiene pass alone stores what admission reads, marker or not.
#[cfg(target_os = "linux")]
#[test]
fn the_hygiene_pass_stores_the_size_of_every_shared_cache() {
    let (root, state, target) = target_with(4096);
    let slot = crate::cargo_pool::pool_root(&target)
        .unwrap()
        .join("slot-1");
    let scratch = root.path().canonicalize().unwrap().join("scratch");
    for other in [&slot, &scratch] {
        fs::create_dir_all(other).unwrap();
        fs::write(other.join("artifact"), [1; 16]).unwrap();
    }
    let pass = |room: &dyn Fn() -> bool| {
        let mut report = crate::disk_hygiene::HygieneReport::new(Duration::ZERO, false);
        let id = std::os::unix::fs::MetadataExt::dev(&target.metadata().unwrap());
        let limits = crate::disk_hygiene::Thresholds::default();
        let device = crate::disk_hygiene::Device::new(id, target.clone(), Some(u64::MAX), limits);
        report.devices.insert(id, device);
        crate::disk_watermark::record_configured(
            &state,
            [],
            crate::disk_watermark::CargoTargets {
                review_fallback: None,
                shared: std::slice::from_ref(&target),
                live: &[],
                cap_bytes: u64::MAX,
            },
            std::slice::from_ref(&scratch),
            &mut report,
            room,
        );
        report.summary.skipped.join("\n")
    };
    let lock = state.join("disk-measurement");
    let locked = || {
        crate::cargo_cache::try_exclusive_lease(&lock)
            .unwrap()
            .is_none()
    };

    fs::create_dir_all(&state).unwrap();
    let first = removing(&lock);
    let skipped = pass(&|| true);
    assert!(skipped.contains("another disk hygiene pass"), "{skipped}");
    assert!(!state.join("cargo-size").exists() && !state.join("disk-growth.json").exists());
    drop(first);

    // The samples come first: a budget that ends with them leaves no size behind.
    let skipped = pass(&|| {
        assert!(locked());
        !state.join("disk-growth.json").exists()
    });
    assert!(skipped.contains("cargo sizes not stored"), "{skipped}");
    assert!(
        skipped.contains("measurement budget are not stored"),
        "{skipped}"
    );
    assert!(!state.join("cargo-size").exists());

    // A growth sample synced past the budget is a skipped sample of the pass.
    let ended = std::cell::Cell::new(false);
    let growth = state.join("disk-growth.json");
    fs::remove_file(&growth).unwrap();
    let skipped = pass(&|| {
        ended.set(ended.get() || synced(&growth));
        !ended.get()
    });
    let ungrown = "disk growth unavailable: disk measurement budget exhausted";
    assert!(skipped.contains(ungrown) && !growth.exists(), "{skipped}");

    // The last cache's size is synced past the budget: it is not published.
    let ended = std::cell::Cell::new(false);
    let last = record(&state, &slot);
    let skipped = pass(&|| {
        ended.set(ended.get() || last.exists() && synced(&last));
        !ended.get()
    });
    let unstored = "slot-1: size not stored: disk measurement budget exhausted";
    assert!(skipped.contains(unstored), "{skipped}");
    assert!(!staged(&last));
    assert!(stored_bytes(&state, &target) >= 4096);
    assert_eq!(probe(&state, &slot), Reading::Unmeasured);

    pass(&|| {
        assert!(locked());
        true
    });

    assert!(stored_bytes(&state, &target) >= 4096);
    assert!(stored_bytes(&state, &slot) > 0);
    assert_eq!(probe(&state, &scratch), Reading::Unmeasured);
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

/// A stage that is over leaves the stored size of the target it did not remove.
#[test]
fn a_reset_after_the_deadline_keeps_the_stored_size() {
    let (_root, state, target) = target_with(1);
    store(&state, &target, 4096);
    let error = reset(&state, &target, Some(Instant::now())).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert_eq!(stored_bytes(&state, &target), 4096);
    reset(&state, &target, None).unwrap();
    assert_eq!(stored(&state, &target), Reading::Unmeasured);
}

/// The journal sync of a removal outlasts the stage: the directory stays and so does its size.
#[test]
fn a_journal_sync_past_the_deadline_keeps_the_directory_and_its_size() {
    let (_root, state, target) = target_with(1);
    store(&state, &target, 4096);
    let second = Duration::from_secs(1);
    crate::run::record_io::delay_next_sync(second * 3);
    let error = crate::cleanup_policy::remove_until(
        &target,
        None,
        Some(&state),
        "fixture",
        Some(Instant::now() + second * 2),
        || fs::remove_dir_all(&target),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(target.is_dir());
    assert_eq!(stored_bytes(&state, &target), 4096);
}
