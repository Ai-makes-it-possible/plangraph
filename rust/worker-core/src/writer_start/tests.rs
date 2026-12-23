use super::*;
use serde_json::json;
use std::ffi::OsStr;

const GB: u64 = 1_000_000_000;

/// Mounted build drives of 1000 GB each; only the one whose name ends in `-small` has 65 GB free.
struct Mounts(Vec<PathBuf>);

impl MountProbe for Mounts {
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        Ok(self.0.clone())
    }
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        let index = self.0.iter().position(|own| own == path);
        Ok((index.map_or(0, |index| index as u64 + 1), 1))
    }
    fn writable(&self, _: &Path, _: bool) -> bool {
        true
    }
    fn sample(&self, path: &Path) -> io::Result<DiskSpace> {
        Ok(room(path))
    }
}

/// The free and total size of a fixture drive.
fn room(path: &Path) -> DiskSpace {
    let small = path.to_string_lossy().ends_with("-small");
    DiskSpace {
        free: if small { 65 * GB } else { 500 * GB },
        total: 1000 * GB,
    }
}

#[test]
fn a_writer_is_unbuilt_until_its_first_check_has_ended() {
    let come = |role: &str, status: &str, checks: Value, mark: Value| {
        build_to_come(role, status, &checks, &mark, &json!({"mount":"/work-a"}))
    };
    let unbuilt = Some(Some(PathBuf::from("/work-a")));
    for checks in [
        Value::Null,
        json!({"status":"running"}),
        json!({"status":"busy"}),
    ] {
        assert_eq!(come("implement", "running", checks, Value::Null), unbuilt);
    }
    for status in ["passed", "failed"] {
        let checks = json!({"status": status});
        assert_eq!(come("implement", "running", checks, Value::Null), None);
    }
    let retry = json!({"status":"running"});
    assert_eq!(come("implement", "running", retry, json!(true)), None);
    assert_eq!(come("review", "running", Value::Null, Value::Null), None);
    assert_eq!(
        come("implement", "completed", Value::Null, Value::Null),
        None
    );
    let unnamed = build_to_come("", "running", &Value::Null, &Value::Null, &Value::Null);
    assert_eq!(unnamed, Some(None));
}

#[test]
fn a_record_keeps_that_its_first_check_ended() {
    let mut record = json!({"fast_checks":{"status":"busy"}});
    keep_first_check(&mut record);
    assert!(record["first_check_ended"].is_null());
    record["fast_checks"] = json!({"status":"failed"});
    keep_first_check(&mut record);
    record["fast_checks"] = json!({"status":"running"});
    keep_first_check(&mut record);
    assert_eq!(record["first_check_ended"], true);
}

/// The first drive of an ordered list has no room for a second start; work and build both move on.
#[test]
fn both_drives_of_a_start_are_the_first_in_order_with_room_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let drives = [root.join("a-small"), root.join("b-large")];
    for drive in &drives {
        std::fs::create_dir(drive).unwrap();
    }
    let list = std::env::join_paths(&drives).unwrap();
    let lookup = |key: &str| match key {
        work_disks::WORKTREE_MOUNTS | cargo_build_target::BUILD_MOUNTS => Some(list.clone()),
        "PLANGRAPH_WORKTREE_DRIVE_POLICY" | "PLANGRAPH_BUILD_DRIVE_POLICY" => {
            Some(OsStr::new("ordered:8:8").into())
        }
        _ => None,
    };
    let probe = Mounts(drives.to_vec());
    let ask = |unbuilt: &[Option<PathBuf>], intent| {
        let sample = |path: &Path| Ok(room(path));
        next_start(&lookup, unbuilt, None, "fixture", intent, sample, &probe)
    };
    let first = ask(&[], Intent::Ask).unwrap();
    assert!(first.work.unwrap().0.starts_with(&drives[0]));
    assert_eq!(first.build.unwrap().mount.as_ref(), Some(&drives[0]));
    let unbuilt = [Some(drives[0].clone())];
    for intent in [Intent::Ask, Intent::Take] {
        let second = ask(&unbuilt, intent).unwrap();
        assert!(second.work.unwrap().0.starts_with(&drives[1]), "{intent:?}");
        assert_eq!(second.build.unwrap().mount.as_ref(), Some(&drives[1]));
    }
    // A pin that admission chose is dropped once its drive has no room.
    let pin = ask(&[], Intent::Take).unwrap().build.unwrap();
    let sample = |path: &Path| Ok(room(path));
    let moved = next_start(
        &lookup,
        &unbuilt,
        Some(&pin),
        "fixture",
        Intent::Take,
        sample,
        &probe,
    );
    assert_eq!(
        moved.unwrap().build.unwrap().mount.as_ref(),
        Some(&drives[1])
    );
    // With no drive left the refusal names each one, what it has and what was asked.
    let many = vec![None; 30];
    let sample = |_: &Path| {
        Ok(DiskSpace {
            free: 65 * GB,
            total: 1000 * GB,
        })
    };
    let refused = next_start(
        &lookup,
        &many,
        None,
        "fixture",
        Intent::Take,
        sample,
        &probe,
    );
    let full = refused.unwrap_err().to_string();
    for part in ["disk_low:", "a-small", "65 GB free", "150 GB asked"] {
        assert!(full.contains(part), "{full}");
    }
}

/// A host registry that cannot be read leaves a question without a build drive; taking refuses.
#[cfg(unix)]
#[test]
fn an_unreadable_host_profile_fails_the_take_and_not_the_question() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("plangraph", dir.path().join("plangraph")).unwrap();
    let lookup = |key: &str| (key == "XDG_CONFIG_HOME").then(|| dir.path().into());
    let probe = Mounts(vec![]);
    let ask = |intent| {
        let sample = |path: &Path| Ok(room(path));
        next_start(&lookup, &[], None, "fixture", intent, sample, &probe)
    };
    assert!(ask(Intent::Ask).unwrap().build.is_none());
    assert!(ask(Intent::Take).is_err());
}
