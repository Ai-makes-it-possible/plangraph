use super::*;
use std::io::Write;

/// Populate a token fixture without ever placing its bytes on a process command line.
fn token_file(dir: &Path, mode: u32) -> PathBuf {
    let path = dir.join("registration-token");
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(mode)
        .open(&path)
        .unwrap()
        .write_all(b"fixture-token\n")
        .unwrap();
    path
}

/// The credential file is consumed before configuration validation and on unsafe mode.
#[test]
fn repository_token_is_consumed_even_when_configuration_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = token_file(dir.path(), 0o600);
    let err = run(
        dir.path(),
        false,
        &[
            "--token-file".into(),
            path.to_string_lossy().into_owned(),
            "--config".into(),
            dir.path()
                .join("missing.toml")
                .to_string_lossy()
                .into_owned(),
        ],
    )
    .unwrap_err();
    assert!(err.contains("missing.toml"));
    assert!(!err.contains("fixture-token"));
    assert!(!path.exists());

    let path = token_file(dir.path(), 0o644);
    assert!(take_token(&path).unwrap_err().contains("0600"));
    assert!(!path.exists());

    let target = token_file(dir.path(), 0o600);
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(take_token(&link).is_err());
    assert!(!link.is_symlink());
    assert!(target.exists());
}

/// Extract the same pinned tarball the service consumes, and refuse a wrong pin.
#[test]
fn repository_runner_tarball_supplies_the_unprivileged_service() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("package");
    fs::create_dir_all(package.join("bin")).unwrap();
    for part in ["config.sh", "bin/runsvc.sh"] {
        fs::write(package.join(part), b"fixture package file\n").unwrap();
    }
    let tar = dir.path().join("fake.tar.gz");
    assert!(Command::new("tar")
        .args(["-czf"])
        .arg(&tar)
        .arg("-C")
        .arg(&package)
        .arg(".")
        .status()
        .unwrap()
        .success());
    let pin = super::super::download::sha256_file(&tar).unwrap();
    assert!(verified_archive(&tar, &"0".repeat(64)).is_err());
    let dest = dir.path().join("runner");
    fs::create_dir(&dest).unwrap();
    let mut extract = Command::new("tar");
    extract.current_dir(&dest);
    unpack(&mut extract, verified_archive(&tar, &pin).unwrap()).unwrap();
    assert_eq!(
        fs::read(dest.join("bin/runsvc.sh")).unwrap(),
        b"fixture package file\n"
    );

    let unit = unit_contents("runner1", &dest, dir.path()).unwrap();
    assert!(unit.contains("User=runner1\n"));
    assert!(unit.contains(&format!("WorkingDirectory={}\n", dest.display())));
    assert!(unit.contains(&format!("ExecStart={}/runsvc.sh\n", dest.display())));
    assert!(!unit.contains("TOKEN"));
    assert!(unit_contents("runner1", Path::new("/tmp/\nUser=root"), dir.path()).is_err());
}
