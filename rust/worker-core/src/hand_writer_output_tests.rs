//! Exercise the race window and restart through the shared hand-writer removal boundary.
use super::*;
use crate::disk_runtime::hygiene_cleanup_references;
use std::{
    os::unix::fs::symlink,
    process::{Command, Stdio},
    time::Duration,
};

/// A real output directory and its checkout-local recovery location.
fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, Identity) {
    let temp = tempfile::tempdir().unwrap();
    let clone = temp.path().join("clone");
    let target = clone.join("rust/target");
    fs::create_dir_all(clone.join(".git")).unwrap();
    fs::create_dir_all(target.join("nested")).unwrap();
    fs::write(target.join("nested/artifact"), b"keep").unwrap();
    let id = identity(&target.metadata().unwrap());
    (temp, clone, target, id)
}

/// A producer opens an artifact after the proof, before the rename.
#[test]
fn late_open_restores_the_output_name() {
    let (_temp, clone, target, id) = fixture();
    let mut child = None;
    let result = reclaim(
        &clone,
        &target,
        id,
        false,
        Some(Instant::now() + Duration::from_secs(10)),
        || {
            let mut process = Command::new("sh")
                .args(["-c", "exec 3< \"$1\"; echo ready; exec sleep 60", "sh"])
                .arg(target.join("nested/artifact"))
                .stdout(Stdio::piped())
                .spawn()?;
            use std::io::BufRead as _;
            let mut ready = String::new();
            io::BufReader::new(process.stdout.take().unwrap()).read_line(&mut ready)?;
            child = Some(process);
            assert_eq!(ready, "ready\n");
            Ok(())
        },
        |parked| {
            let inventory = hygiene_cleanup_references(Instant::now() + Duration::from_secs(5))?;
            if inventory.blocks(parked) {
                return Err(io::Error::other("output in use"));
            }
            Ok(())
        },
    );
    if let Some(mut child) = child {
        let _ = child.kill();
        child.wait().unwrap();
    }
    assert_eq!(result.unwrap_err().to_string(), "output in use");
    assert_eq!(fs::read(target.join("nested/artifact")).unwrap(), b"keep");
    assert!(pending(&clone).unwrap().is_none());
}

/// Replacement by a symlink after the proof never redirects removal.
#[test]
fn changed_output_does_not_follow_a_symlink() {
    let (temp, clone, target, id) = fixture();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("artifact"), b"outside").unwrap();
    assert!(reclaim(
        &clone,
        &target,
        id,
        false,
        None,
        || {
            fs::rename(&target, clone.join("saved"))?;
            symlink(&outside, &target)
        },
        |_| panic!("identity replacement must prevent authorization"),
    )
    .is_err());
    assert_eq!(fs::read(outside.join("artifact")).unwrap(), b"outside");
    assert!(target.is_symlink());
    assert!(clone.join("saved/nested/artifact").is_file());
}

/// A stopped pass leaves the exact renamed folder discoverable and safe to finish.
#[test]
fn next_pass_recovers_an_interrupted_rename() {
    let (_temp, clone, target, id) = fixture();
    let interrupted = std::panic::catch_unwind(|| {
        let _ = reclaim(
            &clone,
            &target,
            id,
            false,
            None,
            || Ok(()),
            |_| panic!("pass stopped after rename"),
        );
    });
    assert!(interrupted.is_err());
    let (original, parked) = pending(&clone).unwrap().unwrap();
    assert_eq!(original, target);
    assert!(!target.exists());
    assert!(parked.join("nested/artifact").is_file());
    reclaim(&clone, &target, id, true, None, || Ok(()), |_| Ok(())).unwrap();
    assert!(!parked.exists());
    assert!(pending(&clone).unwrap().is_none());
}

/// If the original name was taken again, keep both separate outputs.
#[test]
fn occupied_original_preserves_both_on_restore() {
    let (_temp, clone, target, id) = fixture();
    let reason = reclaim(
        &clone,
        &target,
        id,
        false,
        None,
        || Ok(()),
        |_| {
            fs::create_dir(&target)?;
            fs::write(target.join("new"), b"new build")?;
            Err(io::Error::other("output in use"))
        },
    )
    .unwrap_err();
    assert!(
        reason.to_string().contains("original name occupied"),
        "{reason}"
    );
    let (_, parked) = pending(&clone).unwrap().unwrap();
    assert!(parked.join("nested/artifact").is_file());
    assert_eq!(fs::read(target.join("new")).unwrap(), b"new build");
}

/// The cleaner ignores its held directory but sees a separate descriptor in the same process.
#[test]
fn post_rename_inventory_ignores_only_the_pinned_descriptor() {
    let (_temp, clone, target, id) = fixture();
    reclaim(
        &clone,
        &target,
        id,
        false,
        None,
        || Ok(()),
        |parked| {
            let inventory = || hygiene_cleanup_references(Instant::now() + Duration::from_secs(5));
            assert!(!inventory()?.blocks(parked));
            let other = File::open(parked)?;
            assert!(inventory()?.blocks(parked));
            drop(other);
            Ok(())
        },
    )
    .unwrap();
    assert!(!target.exists());
    assert!(pending(&clone).unwrap().is_none());
}
