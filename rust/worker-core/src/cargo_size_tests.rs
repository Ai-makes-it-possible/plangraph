use super::*;
use std::cell::Cell;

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

/// The stored path: the answer and whether it began a recorder.
fn read(target: &Path) -> (io::Result<Reading>, bool) {
    let began = Cell::new(false);
    let answer = size_with(target, WITHIN, no_walk, |_| began.set(true));
    (answer, began.get())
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
    assert_eq!(size(&absent, WITHIN, never).unwrap(), (0, None));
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

    let (answer, began) = read(&target);

    let (bytes, age) = answer.unwrap();
    assert!(bytes == 7 && (60..65).contains(&age.unwrap()), "{age:?}");
    assert!(!began);
}

#[test]
fn a_measurement_older_than_six_hundred_seconds_answers_and_begins_one_recorder() {
    let (_root, target) = target_with(4096);
    stored(&target, 7, 598);
    assert!(!read(&target).1);

    stored(&target, 7, 601);
    let (answer, began) = read(&target);
    assert_eq!(answer.unwrap().0, 7);
    assert!(began);

    let _running = walking(&target);
    let (answer, began) = read(&target);
    assert_eq!(answer.unwrap().0, 7);
    assert!(!began);
}

#[test]
fn without_a_measurement_the_recorder_begins_and_the_refusal_names_it() {
    let (_root, target) = target_with(4096);

    let (answer, began) = read(&target);

    let error = answer.unwrap_err().to_string();
    assert!(
        error.contains("is not measured yet; a background measurement is running"),
        "{error}"
    );
    assert!(began);
}

#[test]
fn without_a_measurement_a_running_walk_is_not_joined_or_overwritten() {
    let (_root, target) = target_with(4096);
    let _running = walking(&target);

    let (answer, began) = read(&target);

    let error = answer.unwrap_err().to_string();
    assert!(error.contains("measurement is running"), "{error}");
    assert!(!began);
    record(&target).unwrap();
    assert!(!sibling(&target, ".plangraph-size.json").unwrap().exists());
}

#[cfg(unix)]
#[test]
fn a_replaced_target_drops_the_old_measurement() {
    let (_root, target) = target_with(4096);
    stored(&target, u64::MAX, 0);
    // Renaming keeps the old inode in use, so the new directory cannot reuse it.
    fs::rename(&target, target.with_file_name("old")).unwrap();
    fs::create_dir(&target).unwrap();

    let error = read(&target).0.unwrap_err().to_string();

    assert!(error.contains("not measured yet"), "{error}");
}

#[test]
fn while_the_target_can_be_deleted_a_walk_of_this_call_answers_and_is_stored() {
    let (_root, target) = target_with(4096);
    let _removing = removing(&target);
    stored(&target, u64::MAX, 0);

    let (bytes, age) = size(&target, WITHIN, never).unwrap();

    assert!(
        (4096..u64::MAX).contains(&bytes) && age.is_none(),
        "{bytes}"
    );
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
    let (answer, began) = read(&target);
    let error = answer.unwrap_err().to_string();
    assert!(error.contains("cannot be stored"), "{error}");
    assert!(!began);
    let _removing = removing(&target);
    assert!(size(&target, WITHIN, never).unwrap().0 >= 4096);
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
