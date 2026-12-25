//! One owner each for the Git read and the untrusted-file opener.
#![cfg(unix)]
use pg_worker_core::{
    git::{git_bytes, git_bytes_isolated, GitError},
    run::record_io::open_regular,
};
use std::{fs, io::ErrorKind, os::unix::fs::symlink, path::Path, process::Command};

fn init(dir: &Path, name: &str) {
    for args in [
        &["init", "--quiet"][..],
        &["config", "plangraph.name", name],
    ] {
        let status = Command::new("git").current_dir(dir).args(args).status();
        assert!(status.unwrap().success(), "{args:?}");
    }
}

#[test]
fn an_isolated_read_ignores_inherited_git_variables_and_keeps_errors_and_bytes() {
    let (own, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    init(own.path(), "own");
    init(other.path(), "other");
    std::env::set_var("GIT_DIR", other.path().join(".git"));
    let read = ["config", "plangraph.name"];
    assert_eq!(git_bytes(own.path(), &read).unwrap(), b"other\n");
    assert_eq!(git_bytes_isolated(own.path(), &read).unwrap(), b"own\n");
    std::env::remove_var("GIT_DIR");
    let failed = git_bytes_isolated(own.path(), &["cat-file", "-t", "0123"]).unwrap_err();
    let GitError::Failed { args, stderr, .. } = failed else {
        panic!("{failed}");
    };
    assert_eq!(args, "cat-file -t 0123");
    assert!(!stderr.is_empty());
}

#[test]
fn only_a_regular_file_is_opened() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    fs::write(&file, "x").unwrap();
    assert!(open_regular(&file).is_ok());
    let link = dir.path().join("link");
    symlink(&file, &link).unwrap();
    let pipe = dir.path().join("pipe");
    assert!(Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap()
        .success());
    for path in [&link, &pipe, &dir.path().to_path_buf()] {
        let error = open_regular(path).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{path:?}: {error}");
    }
    let missing = open_regular(&dir.path().join("missing")).unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::NotFound);
}
