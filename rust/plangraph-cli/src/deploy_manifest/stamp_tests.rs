use super::stamp::ReleaseStamp;
use std::fs;
use std::path::Path;

fn commit(repo: &Path, message: &str) {
    pg_worker_core::git::git(repo, &["add", "."]).unwrap();
    pg_worker_core::git::git(
        repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            message,
        ],
    )
    .unwrap();
}

#[test]
fn exceptions_only_change_changes_release_stamp() {
    let repo = tempfile::tempdir().unwrap();
    let repo = repo.path();
    pg_worker_core::git::git(repo, &["init", "-q"]).unwrap();
    fs::create_dir(repo.join("rust")).unwrap();
    fs::create_dir(repo.join("deploy")).unwrap();
    fs::write(repo.join("rust/source.rs"), "const VALUE: u8 = 0;").unwrap();
    let manifest = repo.join("deploy/manifest.toml");
    fs::write(&manifest, "# fixture").unwrap();
    commit(repo, "absent exceptions");
    let absent = ReleaseStamp::from_repo(repo).unwrap();
    let exceptions = repo.join("deploy/exceptions.toml");
    fs::write(&exceptions, "").unwrap();
    commit(repo, "empty exceptions");
    let empty = ReleaseStamp::from_repo(repo).unwrap();
    fs::write(&exceptions, "# fixture exception policy").unwrap();
    commit(repo, "changed exceptions");
    let changed = ReleaseStamp::from_repo(repo).unwrap();
    assert_eq!(absent.rust_tree, changed.rust_tree);
    assert_eq!(empty.rust_tree, changed.rust_tree);
    assert_ne!(absent.digest, empty.digest);
    assert_ne!(absent.digest, changed.digest);
    assert_ne!(empty.digest, changed.digest);

    fs::write(&manifest, "# changed fixture").unwrap();
    commit(repo, "changed manifest only");
    let updated_manifest = ReleaseStamp::from_repo(repo).unwrap();
    assert_ne!(updated_manifest.manifest_sha256, changed.manifest_sha256);
    assert_ne!(updated_manifest.digest, changed.digest);

    fs::remove_file(&exceptions).unwrap();
    fs::create_dir(&exceptions).unwrap();
    fs::write(exceptions.join("wrong-type"), "").unwrap();
    commit(repo, "invalid exceptions tree");
    assert!(ReleaseStamp::from_repo(repo)
        .unwrap_err()
        .to_string()
        .contains("deploy/exceptions.toml"));
}

/// A killed or failing Git says nothing about whether the path exists.
#[cfg(unix)]
#[test]
fn a_bounded_read_answers_none_only_for_a_path_the_commit_lacks() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    pg_worker_core::git::git(&repo, &["init", "-q"]).unwrap();
    fs::write(repo.join("present"), "content").unwrap();
    commit(&repo, "one");
    let limit = std::time::Duration::from_secs(30);
    let read = |path| super::stamp::committed_blob_within(&repo, "HEAD", path, limit);
    assert_eq!(read("present").unwrap(), Some(b"content".to_vec()));
    assert_eq!(read("absent").unwrap(), None);
    assert!(super::stamp::committed_blob_within(&repo, &"0".repeat(40), "present", limit).is_err());
    let killed = pg_worker_core::executable_test_support::write_script(
        root.path(),
        "git",
        "#!/bin/sh\nkill -KILL $$\n",
    );
    let failure = super::stamp::blob_from(&killed, &repo, "HEAD", "present", limit).unwrap_err();
    assert!(failure.to_string().contains("signal"), "{failure}");
}
