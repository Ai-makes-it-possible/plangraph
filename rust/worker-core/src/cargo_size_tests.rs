use super::*;

/// The numbers here are the spec's, not the module's constants.
const WITHIN: Duration = Duration::from_secs(10);
const SHORT: Duration = Duration::from_millis(200);

fn target_with(bytes: usize) -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().canonicalize().unwrap().join("cargo-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("artifact"), vec![1; bytes]).unwrap();
    (root, target)
}

fn never(_: &Path) -> io::Result<()> {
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

/// The stored path: the answer and whether it began a recorder.
fn probe(target: &Path) -> (io::Result<Reading>, bool) {
    let (began, begun) = mpsc::channel();
    let refresh = move |_: &Path| {
        began.send(()).unwrap();
        Ok(())
    };
    let answer = size_with(target, WITHIN, no_walk, refresh);
    (answer, begun.try_recv().is_ok())
}

fn bytes_of(reading: io::Result<Reading>) -> u64 {
    match reading.unwrap() {
        Reading::Walked(bytes) | Reading::Stored { bytes, .. } => bytes,
        other => panic!("{other:?}"),
    }
}

/// Hold the lease a trim or a deletion holds.
fn removing(target: &Path) -> crate::cargo_cache::ExclusiveLease {
    crate::cargo_cache::try_exclusive_lease(target)
        .unwrap()
        .unwrap()
}

/// Hold the lease every walk holds.
fn walking(target: &Path) -> crate::cargo_cache::ExclusiveLease {
    removing(&sibling(target, ".plangraph-size").unwrap())
}

fn stored(target: &Path, bytes: u64, age: u64) {
    store(&Measurement {
        path: target.to_path_buf(),
        identity: identity(target).unwrap(),
        bytes,
        measured_at: now() - age,
        error: None,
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

    record(&target).unwrap();

    assert_eq!(load(&target).unwrap().bytes, used);
}

#[test]
fn a_missing_target_holds_nothing() {
    let root = tempfile::tempdir().unwrap();
    let absent = root.path().join("absent");
    assert_eq!(size(&absent, WITHIN, never).unwrap(), Reading::Absent);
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
fn a_stored_measurement_answers_with_its_age_and_no_walk() {
    let (_root, target) = target_with(4096);
    let _building = crate::cargo_cache::try_shared_lease(&target)
        .unwrap()
        .unwrap();
    stored(&target, 7, 60);

    let (answer, began) = probe(&target);

    let Reading::Stored { bytes, age } = answer.unwrap() else {
        panic!("a stored measurement answers");
    };
    assert!(bytes == 7 && (60..65).contains(&age), "{age}");
    assert!(!began);
}

#[test]
fn a_measurement_older_than_six_hundred_seconds_answers_and_begins_one_recorder() {
    let (_root, target) = target_with(4096);
    stored(&target, 7, 598);
    assert!(!probe(&target).1);

    stored(&target, 7, 601);
    let (answer, began) = probe(&target);
    assert_eq!(bytes_of(answer), 7);
    assert!(began);
    let _running = walking(&target);
    let (answer, began) = probe(&target);
    assert_eq!(bytes_of(answer), 7);
    assert!(!began);
}

#[test]
fn without_a_measurement_the_recorder_begins_and_the_answer_says_so() {
    let (_root, target) = target_with(4096);

    let (answer, began) = probe(&target);

    assert_eq!(answer.unwrap(), Reading::Unmeasured);
    assert!(began);
}

#[test]
fn a_recorder_that_cannot_start_is_an_error_at_each_probe() {
    let (_root, target) = target_with(4096);
    let refused = || {
        let stopped = |_: &Path| Err(io::ErrorKind::OutOfMemory.into());
        let error = size_with(&target, WITHIN, no_walk, stopped).unwrap_err();
        assert!(error.to_string().contains("did not start"), "{error}");
    };
    refused();
    refused();
    // An old value does not stand in for the recorder that did not start.
    stored(&target, 7, 601);
    refused();
}

#[test]
fn only_a_walk_makes_a_probe_leave_the_recorder_out() {
    let (_root, target) = target_with(4096);
    let lock = sibling(&target, ".plangraph-size").unwrap();
    let _probing = crate::cargo_cache::try_shared_lease(&lock)
        .unwrap()
        .unwrap();

    let (answer, began) = probe(&target);

    assert_eq!(answer.unwrap(), Reading::Unmeasured);
    assert!(began, "another probe is no running measurement");
}

#[test]
fn a_recorder_waits_for_a_probe_to_finish() {
    let (_root, target) = target_with(4096);
    let lock = sibling(&target, ".plangraph-size").unwrap();
    let probing = crate::cargo_cache::try_shared_lease(&lock)
        .unwrap()
        .unwrap();
    let released = thread::spawn(move || {
        thread::sleep(SHORT);
        drop(probing);
    });

    record(&target).unwrap();

    released.join().unwrap();
    assert!(load(&target).unwrap().bytes >= 4096);
}

#[test]
fn a_walk_that_fails_is_reported_until_a_walk_succeeds() {
    let (_root, target) = target_with(4096);
    let denied = |_: &Path| Err(io::Error::other("closed subdirectory"));
    measure(&target, Instant::now(), denied).unwrap_err();

    let (answer, began) = probe(&target);

    let error = answer.unwrap_err().to_string();
    assert!(
        error.contains("cannot be measured: closed subdirectory"),
        "{error}"
    );
    assert!(began, "the next probe tries again");

    record(&target).unwrap();
    assert!(bytes_of(probe(&target).0) >= 4096);
}

#[test]
fn without_a_measurement_a_running_walk_is_not_joined_or_overwritten() {
    let (_root, target) = target_with(4096);
    let _running = walking(&target);

    let (answer, began) = probe(&target);

    assert_eq!(answer.unwrap(), Reading::Unmeasured);
    assert!(!began);
    record(&target).unwrap();
    assert!(!sibling(&target, ".plangraph-size.json").unwrap().exists());
}

#[test]
fn the_time_limit_covers_every_step_of_a_reading() {
    let (_root, target) = target_with(4096);
    let stuck = |_: &Path| loop {
        thread::park();
    };
    let started = Instant::now();

    let error = size_with(&target, SHORT, no_walk, stuck).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < WITHIN);
}

#[cfg(unix)]
#[test]
fn a_replaced_target_drops_the_old_measurement() {
    let (_root, target) = target_with(4096);
    stored(&target, u64::MAX, 0);
    // Renaming keeps the old inode in use, so the new directory cannot reuse it.
    fs::rename(&target, target.with_file_name("old")).unwrap();
    fs::create_dir(&target).unwrap();

    assert_eq!(probe(&target).0.unwrap(), Reading::Unmeasured);
}

#[test]
fn while_the_target_can_be_deleted_a_walk_of_this_call_answers_and_is_stored() {
    let (_root, target) = target_with(4096);
    let _removing = removing(&target);
    stored(&target, u64::MAX, 0);

    let Reading::Walked(bytes) = size(&target, WITHIN, never).unwrap() else {
        panic!("a walk answers");
    };

    assert!((4096..u64::MAX).contains(&bytes), "{bytes}");
    assert_eq!(load(&target).unwrap().bytes, bytes);
}

#[test]
fn a_walk_that_never_ends_or_cannot_start_deletes_nothing() {
    let (_root, target) = target_with(4096);
    let _removing = removing(&target);
    stored(&target, u64::MAX, 0);
    let started = Instant::now();

    let running = walking(&target);
    let (walked, walks) = mpsc::channel();
    let second = move |_: &Path| {
        walked.send(()).unwrap();
        Ok(1)
    };
    let error = size_with(&target, SHORT, second, never).unwrap_err();
    assert!(error.to_string().contains("nothing is deleted"), "{error}");
    assert!(walks.try_recv().is_err());
    drop(running);

    let error = size_with(&target, SHORT, hang, never).unwrap_err();
    assert!(error.to_string().contains("nothing is deleted"), "{error}");
    assert!(started.elapsed() < WITHIN);
}

#[test]
fn a_walk_that_fails_while_the_target_can_be_deleted_says_nothing_is_deleted() {
    let (_root, target) = target_with(4096);
    let _removing = removing(&target);
    let denied = |_: &Path| Err(io::ErrorKind::PermissionDenied.into());

    let error = size_with(&target, WITHIN, denied, never).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("nothing is deleted"), "{error}");
}

#[test]
fn a_measurement_that_cannot_be_stored_is_reported() {
    let (_root, target) = target_with(4096);
    fs::create_dir(sibling(&target, ".plangraph-size.json").unwrap()).unwrap();

    record(&target).unwrap_err();
    let (answer, began) = probe(&target);
    let error = answer.unwrap_err().to_string();
    assert!(error.contains("cannot be stored"), "{error}");
    assert!(!began);
    let _removing = removing(&target);
    let error = size(&target, WITHIN, never).unwrap_err().to_string();
    assert!(
        error.contains("not stored") && error.contains("nothing is deleted"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn an_old_measurement_does_not_answer_after_a_failed_walk_that_was_not_stored() {
    let (root, _) = target_with(0);
    // The record's name fits the 255 byte limit; the atomic writer's temporary name does not.
    let target = root.path().canonicalize().unwrap().join("t".repeat(220));
    fs::create_dir(&target).unwrap();
    let old = Measurement {
        path: target.clone(),
        identity: identity(&target).unwrap(),
        bytes: 7,
        measured_at: now(),
        error: None,
    };
    let record = sibling(&target, ".plangraph-size.json").unwrap();
    fs::write(&record, serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(bytes_of(probe(&target).0), 7);
    let denied = |_: &Path| Err(io::Error::other("closed subdirectory"));

    let error = measure(&target, Instant::now(), denied)
        .unwrap_err()
        .to_string();

    assert!(
        error.contains("closed subdirectory") && error.contains("was not stored"),
        "{error}"
    );
    let error = probe(&target).0.unwrap_err().to_string();
    assert!(error.contains("cannot be stored"), "{error}");
}

#[test]
fn the_scheduled_run_gives_up_at_its_time_limit() {
    let started = Instant::now();

    assert!(!within(started + SHORT, || loop {
        thread::park();
    })
    .unwrap());
    assert!(!within(started, || panic!("no time left, no measurement")).unwrap());
    assert!(within(Instant::now() + WITHIN, || {}).unwrap());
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
    let error = record(&target).unwrap_err();
    fs::set_permissions(&closed, open).unwrap();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}
