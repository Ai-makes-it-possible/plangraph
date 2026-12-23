use super::*;
use crate::host_profile::HostProfile;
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
fn a_writer_is_unbuilt_until_its_record_says_it_built() {
    let come = |role: &str, status: &str, mark: Value| {
        let cwd = json!("/work-a/plangraph/worktrees/run-a");
        let older = Value::Null;
        build_to_come(
            role,
            status,
            &mark,
            &older,
            &cwd,
            &json!({"mount":"/build-a"}),
        )
    };
    let named = Some(unbuilt("/work-a/plangraph/worktrees/run-a", "/build-a"));
    assert_eq!(come("implement", "running", Value::Null), named);
    assert_eq!(come("implement", "running", json!(true)), None);
    assert_eq!(come("review", "running", Value::Null), None);
    assert_eq!(come("implement", "completed", Value::Null), None);
    let null = Value::Null;
    let unnamed = build_to_come("", "running", &null, &null, &null, &null);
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

/// The refusals of the question and of the take on a host configured under `config`.
fn refusals_under(config: &Path) -> [String; 2] {
    let lookup = |key: &str| (key == "XDG_CONFIG_HOME").then(|| config.into());
    let probe = Mounts(vec![]);
    [Intent::Ask, Intent::Take].map(|intent| {
        let sample = |path: &Path| Ok(room(path));
        let refused = next_start(&lookup, &[], None, "fixture", intent, sample, &probe);
        refused.unwrap_err().to_string()
    })
}

/// A host registry that cannot be read refuses the question as it refuses the take.
#[cfg(unix)]
#[test]
fn an_unreadable_host_registry_refuses_the_question_and_the_take() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("plangraph", dir.path().join("plangraph")).unwrap();
    refusals_under(dir.path());
}

/// The registry reads and names the checkout, but the host profile in it cannot be read.
#[test]
fn an_unreadable_host_profile_refuses_the_question_and_the_take() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().join("checkout");
    // A directory where the profile file belongs exists and cannot be read as a file.
    std::fs::create_dir_all(HostProfile::path_in(&checkout, "fixture")).unwrap();
    std::fs::create_dir(dir.path().join("plangraph")).unwrap();
    let registry = json!({"self":"fixture",
        "hosts":[{"id":"fixture","repos":{"plangraph":{"root":checkout}}}]});
    std::fs::write(
        dir.path().join("plangraph/hosts.json"),
        registry.to_string(),
    )
    .unwrap();
    for refused in refusals_under(dir.path()) {
        assert!(refused.contains("host fixture: host profile"), "{refused}");
        assert!(refused.contains("unreadable"), "{refused}");
    }
}

/// [`Mounts`] where one drive detaches after its first reading and leaves its directory on a
/// filesystem that is short of space.
struct Detaches {
    mounts: Mounts,
    drive: PathBuf,
    samples: std::cell::Cell<u32>,
}

impl MountProbe for Detaches {
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        self.mounts.mount_points()
    }
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        if path == self.drive && self.samples.get() > 1 {
            return Ok((99, 1));
        }
        self.mounts.identity(path)
    }
    fn writable(&self, path: &Path, directory: bool) -> bool {
        self.mounts.writable(path, directory)
    }
    fn sample(&self, path: &Path) -> io::Result<DiskSpace> {
        if path != self.drive {
            return self.mounts.sample(path);
        }
        self.samples.set(self.samples.get() + 1);
        let free = if self.samples.get() > 1 { 65 } else { 500 };
        Ok(DiskSpace {
            free: free * GB,
            total: 1000 * GB,
        })
    }
}

#[test]
fn a_pinned_drive_that_detaches_refuses_and_no_other_drive_is_taken_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let drives = [root.join("a-large"), root.join("b-large")];
    for drive in &drives {
        std::fs::create_dir(drive).unwrap();
    }
    let list = std::env::join_paths(&drives).unwrap();
    let lookup = |key: &str| match key {
        work_disks::WORKTREE_MOUNTS | cargo_build_target::BUILD_MOUNTS => Some(list.clone()),
        "PLANGRAPH_BUILD_DRIVE_POLICY" => Some(OsStr::new("ordered:8:8").into()),
        _ => None,
    };
    let sample = |path: &Path| Ok(room(path));
    let take = |pin: Option<&Placement>, unbuilt: &[Unbuilt], probe: &Detaches| {
        next_start(
            &lookup,
            unbuilt,
            pin,
            "fixture",
            Intent::Take,
            sample,
            probe,
        )
    };
    let detaches = || Detaches {
        mounts: Mounts(drives.to_vec()),
        drive: drives[0].clone(),
        samples: Default::default(),
    };
    let mounted = Mounts(drives.to_vec());
    let first = next_start(
        &lookup,
        &[],
        None,
        "fixture",
        Intent::Take,
        sample,
        &mounted,
    );
    let pin = first.unwrap().build.unwrap();
    assert_eq!(pin.mount.as_ref(), Some(&drives[0]));
    let writers = [unbuilt(drives[0].join("run-a"), &drives[0])];
    let lost = take(Some(&pin), &writers, &detaches()).unwrap_err();
    assert!(lost.to_string().contains("mount unavailable"), "{lost}");
}
