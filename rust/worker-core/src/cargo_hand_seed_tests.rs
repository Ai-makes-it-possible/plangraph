use super::*;

/// A blocked preparer cannot keep the launcher waiting for its staged result.
#[test]
fn deadline_releases_the_launcher_before_the_copy_returns() {
    let (release, wait) = mpsc::channel();
    let (finished, completion) = mpsc::channel();
    let end = Instant::now() + Duration::from_millis(30);
    let result = prepare_until(
        end,
        move || {
            // Also cap the fixture wait so a broken deadline can fail the test.
            let _ = wait.recv_timeout(Duration::from_secs(2));
            finished.send(()).unwrap();
            1
        },
        |value| *value,
    );
    assert_eq!(result, None);
    assert!(matches!(
        completion.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    release.send(()).unwrap();
    completion.recv_timeout(Duration::from_secs(2)).unwrap();
}

/// A donor's relocated name cannot redirect its lease outside the held pool directory.
#[test]
fn donor_lease_refuses_a_redirected_lock() {
    let temp = tempfile::tempdir().unwrap();
    let slot = Path::new("slot-1");
    fs::create_dir(temp.path().join(slot)).unwrap();
    let unrelated = temp.path().join("unrelated");
    fs::write(&unrelated, b"fixture").unwrap();
    std::os::unix::fs::symlink(unrelated, temp.path().join("slot-1.plangraph-lock")).unwrap();
    let pool = open_owned_directory(temp.path()).unwrap();
    assert_eq!(
        lease_donor(&pool, slot).err().unwrap().raw_os_error(),
        Some(libc::ELOOP)
    );
}
