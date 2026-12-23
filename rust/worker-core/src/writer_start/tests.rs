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

/// [`Mounts`] where one mounted drive cannot be read.
struct Unreadable(Mounts, PathBuf);

impl MountProbe for Unreadable {
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        self.0.mount_points()
    }
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        self.0.identity(path)
    }
    fn writable(&self, path: &Path, directory: bool) -> bool {
        self.0.writable(path, directory)
    }
    fn sample(&self, path: &Path) -> io::Result<DiskSpace> {
        if path == self.1 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.0.sample(path)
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
    let come = |role: &str, status: &str, mark: Value| {
        let cwd = json!("/work-a/plangraph/worktrees/run-a");
        build_to_come(role, status, &mark, &cwd, &json!({"mount":"/build-a"}))
    };
    let named = Some(unbuilt("/work-a/plangraph/worktrees/run-a", "/build-a"));
    assert_eq!(come("implement", "running", Value::Null), named);
    assert_eq!(come("implement", "running", json!(true)), None);
    assert_eq!(come("review", "running", Value::Null), None);
    assert_eq!(come("implement", "completed", Value::Null), None);
    let unnamed = build_to_come("", "running", &Value::Null, &Value::Null, &Value::Null);
    assert_eq!(unnamed, Some(Unbuilt::default()));
}

/// A writer that names its checkout and the mount of its build.
fn unbuilt(cwd: impl Into<PathBuf>, build: impl Into<PathBuf>) -> Unbuilt {
    Unbuilt {
        cwd: Some(cwd.into()),
        build: Some(build.into()),
    }
}

#[test]
fn a_writer_counts_by_its_drive_of_the_role_and_everywhere_when_that_is_unknown() {
    let work = [PathBuf::from("/work-a"), PathBuf::from("/work-b")];
    let writers = [
        unbuilt("/work-a/plangraph/worktrees/run-a", "/build-a"),
        unbuilt("/work-a/plangraph/worktrees/run-b", "/work-a"),
        Unbuilt::default(),
    ];
    let on = |mount: &str, role| writers_on(&writers, &work, Path::new(mount), role);
    assert_eq!(on("/work-a", Role::Work), 3);
    assert_eq!(on("/work-b", Role::Work), 1);
    assert_eq!(on("/build-a", Role::Build), 2);
    assert_eq!(on("/build-b", Role::Build), 1);
    // On a drive that holds both roles each writer counts once.
    assert_eq!(on("/work-a", Role::Build), 3);
}

/// The work drive has 65 GB free and the writer builds on another drive.
#[test]
fn a_writer_that_builds_elsewhere_still_takes_room_on_its_work_drive() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let [work, build] = ["work-small", "build-large"].map(|name| root.join(name));
    for drive in [&work, &build] {
        std::fs::create_dir(drive).unwrap();
    }
    let lookup = |key: &str| match key {
        work_disks::WORKTREE_MOUNTS => Some(work.clone().into_os_string()),
        cargo_build_target::BUILD_MOUNTS => Some(build.clone().into_os_string()),
        _ => None,
    };
    let probe = Mounts(vec![build.clone()]);
    let ask = |unbuilt: &[Unbuilt]| {
        let sample = |path: &Path| Ok(room(path));
        next_start(
            &lookup,
            unbuilt,
            None,
            "fixture",
            Intent::Ask,
            sample,
            &probe,
        )
    };
    assert!(ask(&[]).is_ok());
    let writer = unbuilt(work_disks::worktree_root(&work).join("run-a"), &build);
    let full = ask(&[writer]).unwrap_err().to_string();
    for part in ["work-small", "65 GB free", "80 GB asked"] {
        assert!(full.contains(part), "{full}");
    }
}

#[test]
fn a_short_build_drive_is_named_with_what_it_has_and_what_was_asked() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let [work, build] = ["work-large", "build-small"].map(|name| root.join(name));
    for drive in [&work, &build] {
        std::fs::create_dir(drive).unwrap();
    }
    let lookup = |key: &str| match key {
        work_disks::WORKTREE_MOUNTS => Some(work.clone().into_os_string()),
        cargo_build_target::BUILD_MOUNTS => Some(build.clone().into_os_string()),
        _ => None,
    };
    let probe = Mounts(vec![build.clone()]);
    let writer = unbuilt(work_disks::worktree_root(&work).join("run-a"), &build);
    for intent in [Intent::Ask, Intent::Take] {
        let writers = std::slice::from_ref(&writer);
        let sample = |path: &Path| Ok(room(path));
        let refused = next_start(&lookup, writers, None, "fixture", intent, sample, &probe);
        let refused = refused.unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::StorageFull, "{intent:?}");
        let full = refused.to_string();
        for part in ["build-small", "65 GB free", "80 GB asked"] {
            assert!(full.contains(part), "{intent:?}: {full}");
        }
    }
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
    let ask = |unbuilt: &[Unbuilt], intent| {
        let sample = |path: &Path| Ok(room(path));
        next_start(&lookup, unbuilt, None, "fixture", intent, sample, &probe)
    };
    let first = ask(&[], Intent::Ask).unwrap();
    assert!(first.work.unwrap().0.starts_with(&drives[0]));
    assert_eq!(first.build.unwrap().mount.as_ref(), Some(&drives[0]));
    let writer = unbuilt(
        work_disks::worktree_root(&drives[0]).join("run-a"),
        &drives[0],
    );
    let writers = [writer];
    for intent in [Intent::Ask, Intent::Take] {
        let second = ask(&writers, intent).unwrap();
        assert!(second.work.unwrap().0.starts_with(&drives[1]), "{intent:?}");
        assert_eq!(second.build.unwrap().mount.as_ref(), Some(&drives[1]));
    }
    // A pin that admission chose is dropped once its drive has no room.
    let pin = ask(&[], Intent::Take).unwrap().build.unwrap();
    let sample = |path: &Path| Ok(room(path));
    let moved = next_start(
        &lookup,
        &writers,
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
    // A pin whose drive is gone or cannot be read refuses; no other drive is taken for it.
    let sample = |path: &Path| Ok(room(path));
    let gone = Mounts(vec![drives[1].clone()]);
    let kept = Some(&pin);
    let lost = next_start(&lookup, &[], kept, "fixture", Intent::Take, sample, &gone);
    assert!(lost.is_err());
    let dead = Unreadable(Mounts(drives.to_vec()), drives[0].clone());
    let lost = next_start(&lookup, &[], kept, "fixture", Intent::Take, sample, &dead);
    assert!(lost.is_err());
    // With no drive left the refusal names each one, what it has and what was asked.
    let many = vec![Unbuilt::default(); 30];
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

/// A host registry that cannot be read refuses the question as it refuses the take.
#[cfg(unix)]
#[test]
fn an_unreadable_host_profile_refuses_the_question_and_the_take() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("plangraph", dir.path().join("plangraph")).unwrap();
    let lookup = |key: &str| (key == "XDG_CONFIG_HOME").then(|| dir.path().into());
    let probe = Mounts(vec![]);
    for intent in [Intent::Ask, Intent::Take] {
        let sample = |path: &Path| Ok(room(path));
        let refused = next_start(&lookup, &[], None, "fixture", intent, sample, &probe);
        assert!(refused.is_err(), "{intent:?}");
    }
}
