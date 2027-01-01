use super::artifact_walk::walk_probe;
use std::{fs, io};

/// Opening a directory removed after metadata is different from being denied access.
#[test]
fn artifact_walk_classifies_directory_open_errors() {
    let scratch = tempfile::tempdir().unwrap();
    let directory = scratch.path().join("target");
    fs::create_dir(&directory).unwrap();
    assert!(directory.symlink_metadata().unwrap().is_dir());
    fs::remove_dir(&directory).unwrap();

    assert_eq!(
        walk_probe(fs::read_dir(&directory)).unwrap_err(),
        "vanished"
    );
    let denied = Err::<fs::ReadDir, _>(io::Error::from_raw_os_error(libc::EACCES));
    assert_eq!(walk_probe(denied).unwrap_err(), "probe_unavailable");
}

/// An iterator error must refuse the walk even if it reports that the directory is gone.
#[test]
fn artifact_walk_classifies_directory_iteration_errors() {
    for (errno, refusal) in [
        (libc::ENOENT, "vanished"),
        (libc::EACCES, "probe_unavailable"),
        (libc::EIO, "probe_unavailable"),
    ] {
        let entry = Some(Err::<fs::DirEntry, _>(io::Error::from_raw_os_error(errno)));
        assert_eq!(walk_probe(entry.transpose()).unwrap_err(), refusal);
    }
}
