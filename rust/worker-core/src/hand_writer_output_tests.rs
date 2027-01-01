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

/// A new protection glob applies at the original path of a parked descendant.
#[test]
fn recovery_keeps_a_descendant_protected_after_rename() {
    const CHILD: &str = "PG_TEST_PARKED_OUTPUT_PROTECTION";
    if std::env::var_os(CHILD).is_none() {
        let config = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "recovery_keeps_a_descendant_protected_after_rename",
                "--nocapture",
            ])
            .env(CHILD, config.path())
            .env("XDG_CONFIG_HOME", config.path())
            .output()
            .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
            "{output:?}"
        );
        return;
    }

    let config = PathBuf::from(std::env::var_os(CHILD).unwrap()).join("plangraph");
    fs::create_dir(&config).unwrap();
    let policy = config.join("protected-projects.json");
    for (use_alias, replaced) in [(false, false), (true, false), (true, true)] {
        let (temp, clone, target, id) = fixture();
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
        let (_, parked) = pending(&clone).unwrap().unwrap();
        assert!(!target.exists());
        if replaced {
            let replacement = temp.path().join("replacement");
            fs::create_dir(&replacement).unwrap();
            symlink(replacement, &target).unwrap();
        }
        let configured = if use_alias {
            let alias = temp.path().join("alias");
            symlink(&clone, &alias).unwrap();
            alias.join("rust/target")
        } else {
            target.clone()
        };
        fs::write(
            &policy,
            serde_json::to_vec(&[configured.join("nested/art*")]).unwrap(),
        )
        .unwrap();
        let result = reclaim(&clone, &target, id, true, None, || Ok(()), |_| Ok(()));
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("protected project"));
        assert!(
            target.join("nested/artifact").is_file() || parked.join("nested/artifact").is_file()
        );
        fs::remove_file(&policy).unwrap();
    }
}

/// A stopped deletion leaves a partial result that cannot be put back into service.
#[test]
fn recovery_never_restores_output_after_an_unlink() {
    let (_temp, clone, target, id) = fixture();
    fs::remove_file(target.join("nested/artifact")).unwrap();
    fs::create_dir(target.join("second")).unwrap();
    let mut entries = fs::read_dir(&target)
        .unwrap()
        .map(|entry| entry.unwrap().file_name());
    let first = entries.next().unwrap();
    let second = entries.next().unwrap();
    drop(entries);
    // A protected entry becomes visible only after the rename, in the second directory.
    let refused = reclaim(
        &clone,
        &target,
        id,
        false,
        None,
        || Ok(()),
        |parked| fs::write(parked.join(&second).join("basic-analysis"), "keep"),
    )
    .unwrap_err();
    assert!(
        refused.to_string().contains("protected project"),
        "{refused}"
    );
    let (_, parked) = pending(&clone).unwrap().unwrap();
    let receipt = state_path(&clone).join(RECORD);
    let record: Record = serde_json::from_slice(&fs::read(receipt).unwrap()).unwrap();
    assert_eq!(record.deleting, Some(true));
    assert!(!parked.join(first).exists());
    let result = reclaim(
        &clone,
        &target,
        id,
        true,
        None,
        || Ok(()),
        |_| Err(io::Error::other("clone in use")),
    );
    assert!(result.is_err());
    assert!(!target.exists());
    fs::remove_file(parked.join(second).join("basic-analysis")).unwrap();
    reclaim(&clone, &target, id, true, None, || Ok(()), |_| Ok(())).unwrap();
    assert!(!parked.exists());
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
            assert!(!inventory()?.blocks(&clone));
            let other = File::open(parked)?;
            assert!(inventory()?.blocks(&clone));
            drop(other);
            Ok(())
        },
    )
    .unwrap();
    assert!(!target.exists());
    assert!(pending(&clone).unwrap().is_none());
}

/// A rebuilt original name keeps the parked copy when the fresh checkout scan finds activity.
#[test]
fn rebuilt_output_requires_fresh_process_evidence() {
    let (_temp, clone, target, id) = fixture();
    let scans = std::cell::Cell::new(0);
    let result = reclaim(
        &clone,
        &target,
        id,
        false,
        None,
        || Ok(()),
        |parked| {
            scans.set(scans.get() + 1);
            if scans.get() == 1 {
                fs::create_dir(&target)?;
                fs::write(target.join("replacement"), "new")?;
                Ok(())
            } else {
                let state = File::open(parked.parent().unwrap())?;
                assert_eq!(load(&state)?.deleting, Some(true));
                Err(io::Error::other("checkout became busy"))
            }
        },
    );
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("checkout became busy"));
    assert_eq!(scans.get(), 2);
    assert!(target.join("replacement").is_file());
    let (_, parked) = pending(&clone).unwrap().unwrap();
    assert!(parked.join("nested/artifact").is_file());
}

/// The replacement scan can move the parked directory, so check its name before unlinking.
#[test]
fn rebuilt_output_rescan_keeps_a_moved_parked_directory_intact() {
    let (_temp, clone, target, id) = fixture();
    let moved = clone.join("moved-output");
    let mut scanned = false;
    let result = reclaim(
        &clone,
        &target,
        id,
        false,
        None,
        || Ok(()),
        |parked| {
            if scanned {
                fs::rename(parked, &moved)
            } else {
                scanned = true;
                fs::create_dir(&target)
            }
        },
    );
    assert!(result.is_err());
    assert_eq!(fs::read(moved.join("nested/artifact")).unwrap(), b"keep");
}
