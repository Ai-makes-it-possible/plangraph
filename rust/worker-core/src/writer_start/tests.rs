use super::*;
use crate::host_profile::HostProfile;
use serde_json::json;
use std::ffi::OsStr;

const GB: u64 = 1_000_000_000;

/// A recorded pressure hold on the build drive refuses both the feeder question and the native take.
#[cfg(unix)]
#[test]
fn a_build_pressure_hold_refuses_asking_and_taking_drives() {
    use crate::disk_pressure::{record, Limits};
    let temp = tempfile::tempdir().unwrap();
    let mount = temp.path().canonicalize().unwrap();
    let state = mount.join("state");
    let lookup = |key: &str| match key {
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        cargo_build_target::BUILD_MOUNTS => Some(mount.clone().into_os_string()),
        _ => None,
    };
    let probe = Mounts(vec![mount.clone()]);
    let sample = |_: &Path| unreachable!("the host has no work mount list");
    for intent in [Intent::Ask, Intent::Take] {
        assert!(next_start(&lookup, &[], None, "fixture", intent, sample, &probe).is_ok());
    }
    record(
        &state,
        100,
        [(1, 4 * GB)].into(),
        Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap(),
    )
    .unwrap();
    assert!(state.join("disk-build-pressure.json").is_file());
    for intent in [Intent::Ask, Intent::Take] {
        let refused =
            next_start(&lookup, &[], None, "fixture", intent, sample, &probe).unwrap_err();
        assert_eq!(
            refused.kind(),
            io::ErrorKind::StorageFull,
            "{intent:?}: {refused}"
        );
        assert!(
            refused.to_string().contains("build hold on device 1"),
            "{intent:?}: {refused}"
        );
    }
}

/// A hold on another drive refuses nothing, and a held build drive is passed over for a free one.
#[cfg(unix)]
#[test]
fn a_hold_refuses_only_starts_on_the_held_drive_and_placement_avoids_it() {
    use crate::disk_pressure::{record, Limits};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (first, second) = (root.join("first"), root.join("second"));
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let state = root.join("state");
    let list = std::env::join_paths([&first, &second]).unwrap();
    let lookup = |key: &str| match key {
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        cargo_build_target::BUILD_MOUNTS => Some(list.clone()),
        _ => None,
    };
    let probe = Mounts(vec![first.clone(), second.clone()]);
    let sample = |_: &Path| unreachable!("the host has no work mount list");
    let limits = Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap();
    let take = || next_start(&lookup, &[], None, "fixture", Intent::Take, sample, &probe);
    // The first drive (device 1) is held: the start goes to the second one.
    record(&state, 100, [(1, 4 * GB)].into(), limits).unwrap();
    let drives = take().unwrap();
    assert_eq!(drives.build.unwrap().mount, Some(second.clone()));
    // A hold on a drive nothing of the start uses refuses nothing.
    record(&state, 200, [(1, 40 * GB), (9, 4 * GB)].into(), limits).unwrap();
    assert!(take().is_ok());
    // Every build drive held: refused, naming the hold.
    record(&state, 300, [(1, 4 * GB), (2, 4 * GB)].into(), limits).unwrap();
    assert_eq!(take().unwrap_err().kind(), io::ErrorKind::StorageFull);
}

/// A held work drive is passed over, for a start and for a question, for one that is not
/// held; every work drive held refuses.
#[cfg(unix)]
#[test]
fn a_held_work_drive_is_passed_over_for_one_that_is_not_held() {
    use crate::disk_pressure::{record, Limits};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (first, second) = (root.join("work-a"), root.join("work-b"));
    let state = root.join("state");
    let list = std::env::join_paths([&first, &second]).unwrap();
    let lookup = |key: &str| match key {
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        work_disks::WORKTREE_MOUNTS => Some(list.clone()),
        _ => None,
    };
    let device = |path: &Path| Some(if path.starts_with(&first) { 1 } else { 2 });
    let limits = Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap();
    let pick = |intent| {
        let sample = |path: &Path| Ok(room(path).into());
        select_work_drive_on(&lookup, &[], intent, sample, &device)
    };
    let root_of = |mount: &Path| work_disks::worktree_root(mount);
    record(&state, 100, [(1, 4 * GB), (2, 40 * GB)].into(), limits).unwrap();
    for intent in [Intent::Take, Intent::Ask] {
        assert_eq!(
            pick(intent).unwrap().unwrap().0,
            root_of(&second),
            "{intent:?}"
        );
    }
    record(&state, 200, [(1, 40 * GB), (2, 40 * GB)].into(), limits).unwrap();
    assert_eq!(pick(Intent::Take).unwrap().unwrap().0, root_of(&first));
    record(&state, 300, [(1, 4 * GB), (2, 4 * GB)].into(), limits).unwrap();
    for intent in [Intent::Take, Intent::Ask] {
        let refused = pick(intent).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::StorageFull, "{intent:?}");
    }
}

/// The temp folder of a start counts, the working directory of the process does not.
#[cfg(unix)]
#[test]
fn admission_of_a_start_reads_its_temp_folder_and_not_the_working_directory() {
    use crate::disk_pressure::{admit_devices_with, path_device, record, Limits};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let state = root.join("state");
    let lookup = |key: &str| match key {
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        "TMPDIR" => Some(root.clone().into_os_string()),
        _ => None,
    };
    let limits = Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap();
    let held = path_device(&root).unwrap();
    record(&state, 100, [(held, 4 * GB)].into(), limits).unwrap();
    let refused = admit_devices_with(&lookup, &[Some(held + 1)]).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::StorageFull);
    // Where the working directory lies on another filesystem, a hold there refuses nothing.
    let own = path_device(&std::env::current_dir().unwrap()).unwrap();
    if own != held {
        record(&state, 200, [(own, 4 * GB), (held, 40 * GB)].into(), limits).unwrap();
        assert!(admit_devices_with(&lookup, &[Some(held)]).is_ok());
    }
}

/// A build's admission reads its placement, its temp folder and the checkout it is told of; the
/// working directory of the process is no checkout, and a placement without a recorded device
/// is read from its folder.
#[cfg(unix)]
#[test]
fn build_admission_reads_the_named_checkout_and_not_the_working_directory() {
    use crate::disk_pressure::{admit_placement_with, path_device, record, Checkout, Limits};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let state = root.join("state");
    let lookup = |key: &str| match key {
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        "TMPDIR" => Some(root.clone().into_os_string()),
        _ => None,
    };
    let limits = Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap();
    let here = path_device(&root).unwrap();
    let placement = Placement {
        device: Some(here),
        ..Placement::legacy(root.clone())
    };
    let cwd = std::env::current_dir().unwrap();
    let own = path_device(&cwd).unwrap();
    if own != here {
        record(&state, 100, [(own, 4 * GB), (here, 40 * GB)].into(), limits).unwrap();
        assert!(admit_placement_with(&lookup, &placement, Checkout::Absent("test")).is_ok());
        let refused = admit_placement_with(&lookup, &placement, Checkout::At(&cwd)).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::StorageFull, "{refused}");
    }
    // A legacy placement has no device of its own: its folder's drive counts, no other hold.
    record(
        &state,
        200,
        [(here + 1, 4 * GB), (here, 40 * GB)].into(),
        limits,
    )
    .unwrap();
    let legacy = Placement::legacy(root.clone());
    assert!(admit_placement_with(&lookup, &legacy, Checkout::Absent("test")).is_ok());
}

/// A start without a work drive places its checkout under the spawn state directory, and a hold
/// on that drive refuses it.
#[cfg(target_os = "linux")]
#[test]
fn a_start_without_a_work_drive_is_refused_by_a_hold_on_the_state_drive() {
    use crate::disk_pressure::{path_device, record, Limits};
    let temp = tempfile::tempdir().unwrap();
    let mount = temp.path().canonicalize().unwrap();
    let state = mount.join("state");
    // The temp folder lies on another filesystem, so only the state drive can refuse.
    let lookup = |key: &str| match key {
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        "TMPDIR" => Some("/proc".into()),
        cargo_build_target::BUILD_MOUNTS => Some(mount.clone().into_os_string()),
        _ => None,
    };
    let probe = Mounts(vec![mount.clone()]);
    let sample = |_: &Path| unreachable!("the host has no work mount list");
    let limits = Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap();
    let held = path_device(&mount).unwrap();
    record(&state, 100, [(held, 4 * GB)].into(), limits).unwrap();
    for intent in [Intent::Ask, Intent::Take] {
        let refused =
            next_start(&lookup, &[], None, "fixture", intent, sample, &probe).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::StorageFull, "{intent:?}");
    }
}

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

/// Only a live, unbuilt writer adds disk demand. Its role can be a fix or a legacy writer.
#[test]
fn a_writer_is_unbuilt_until_its_record_says_it_built() {
    let come = |role: &str, status: &str, mark: Value| {
        let cwd = json!("/work-a/plangraph/worktrees/run-a");
        let older = Value::Null;
        build_to_come(
            role,
            "",
            status,
            &mark,
            &older,
            &cwd,
            &json!({"mount":"/build-a"}),
        )
    };
    let named = Some(unbuilt("/work-a/plangraph/worktrees/run-a", "/build-a"));
    assert_eq!(come("implement", "running", Value::Null), named);
    assert_eq!(come("fix", "running", Value::Null), named);
    assert_eq!(come("implement", "running", json!(true)), None);
    assert_eq!(come("review", "running", Value::Null), None);
    for status in ["queued", "completed", "limited", "needs_input", "orphaned"] {
        assert_eq!(come("implement", status, Value::Null), None, "{status}");
    }
    let null = Value::Null;
    let unnamed = build_to_come("", "", "running", &null, &null, &null, &null);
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
#[cfg(unix)]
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

#[cfg(unix)]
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
#[cfg(unix)]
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
    let each = ["a-small", "b-large"];
    for part in ["disk_low:", "65 GB free", "150 GB asked"]
        .iter()
        .chain(&each)
    {
        assert!(full.contains(part), "{full}");
    }
}

/// The refusals of the question and of the take on a host configured under `config`, which
/// lists a build drive with room.
fn refusals_under(config: &Path) -> [String; 2] {
    let drive = config.join("build-large");
    std::fs::create_dir_all(&drive).unwrap();
    let lookup = |key: &str| match key {
        "XDG_CONFIG_HOME" => Some(config.into()),
        cargo_build_target::BUILD_MOUNTS => Some(drive.clone().into_os_string()),
        _ => None,
    };
    let probe = Mounts(vec![drive.clone()]);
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
    let root = dir.path().canonicalize().unwrap();
    std::os::unix::fs::symlink("plangraph", root.join("plangraph")).unwrap();
    let link = std::fs::read(root.join("plangraph/hosts.json")).unwrap_err();
    for refused in refusals_under(&root) {
        assert_eq!(refused, link.to_string());
    }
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

/// [`Mounts`] where one drive detaches as it is read and leaves its directory on a filesystem
/// that is short of space.
struct Detaches {
    mounts: Mounts,
    drive: PathBuf,
    detached: std::cell::Cell<bool>,
}

impl MountProbe for Detaches {
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        self.mounts.mount_points()
    }
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        if path == self.drive && self.detached.get() {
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
        self.detached.set(true);
        Ok(DiskSpace {
            free: 65 * GB,
            total: 1000 * GB,
        })
    }
}

#[cfg(unix)]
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
        detached: Default::default(),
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

/// The answer to a registry that names this host with `role` and lists no build drive.
fn without_build_drives(role: &str, intent: Intent) -> io::Result<Drives> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("plangraph")).unwrap();
    let registry = json!({"self":"fixture","hosts":[{"id":"fixture","roles":[role]}]});
    std::fs::write(
        dir.path().join("plangraph/hosts.json"),
        registry.to_string(),
    )
    .unwrap();
    let lookup = |key: &str| (key == "XDG_CONFIG_HOME").then(|| dir.path().into());
    let sample = |path: &Path| Ok(room(path));
    let probe = Mounts(vec![]);
    next_start(&lookup, &[], None, "fixture", intent, sample, &probe)
}

#[test]
fn a_writer_host_without_build_drives_refuses_the_question_and_the_take() {
    for intent in [Intent::Ask, Intent::Take] {
        let refused = without_build_drives("implement", intent).unwrap_err();
        let refused = refused.to_string();
        assert!(refused.contains("missing build drives"), "{refused}");
    }
    let other = without_build_drives("keeper", Intent::Ask).unwrap();
    assert!(other.build.is_none());
}

#[cfg(unix)]
#[test]
fn a_question_takes_no_round_robin_turn() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let drives = [root.join("a-large"), root.join("b-large")];
    for drive in &drives {
        std::fs::create_dir(drive).unwrap();
    }
    let list = std::env::join_paths(&drives).unwrap();
    let state = root.join("state");
    let lookup = |key: &str| match key {
        work_disks::WORKTREE_MOUNTS | cargo_build_target::BUILD_MOUNTS => Some(list.clone()),
        "PLANGRAPH_WORKTREE_DRIVE_POLICY" | "PLANGRAPH_BUILD_DRIVE_POLICY" => {
            Some(OsStr::new("round-robin:8:8").into())
        }
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        _ => None,
    };
    let probe = Mounts(drives.to_vec());
    let drives_of = |intent| {
        let sample = |path: &Path| Ok(room(path));
        let taken = next_start(&lookup, &[], None, "fixture", intent, sample, &probe).unwrap();
        let work = taken.work.unwrap().0;
        let work = drives.iter().position(|drive| work.starts_with(drive));
        let build = taken.build.unwrap().mount.unwrap();
        let build = drives.iter().position(|drive| *drive == build);
        (work.unwrap(), build.unwrap())
    };
    assert_eq!(drives_of(Intent::Ask), (0, 0));
    assert_eq!(drives_of(Intent::Ask), (0, 0));
    assert!(!state.join("drive-selection").exists());
    assert_eq!(drives_of(Intent::Take), (0, 0));
    assert_eq!(drives_of(Intent::Ask), (1, 1));
    assert_eq!(drives_of(Intent::Ask), (1, 1));
    assert_eq!(drives_of(Intent::Take), (1, 1));
    assert_eq!(drives_of(Intent::Ask), (0, 0));
}

/// [`Mounts`] that counts how often each drive is read.
struct Counted(Mounts, std::cell::RefCell<Vec<PathBuf>>);

impl MountProbe for Counted {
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
        self.1.borrow_mut().push(path.to_path_buf());
        self.0.sample(path)
    }
}

#[cfg(unix)]
#[test]
fn a_start_reads_each_build_drive_once_and_keeps_a_floor_on_the_drives_it_uses() {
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
    let sample = |path: &Path| Ok(room(path));
    let probe = Counted(Mounts(vec![build.clone()]), Default::default());
    let take = |pin| next_start(&lookup, &[], pin, "fixture", Intent::Take, sample, &probe);
    let pin = take(None).unwrap().build.unwrap();
    probe.1.borrow_mut().clear();
    let drives = take(Some(&pin)).unwrap();
    assert_eq!(*probe.1.borrow(), [build.as_path()]);
    assert_eq!(drives.below_floor(&lookup, &[], 40 * GB), None);
    let full = drives.below_floor(&lookup, &[], 75 * GB).unwrap();
    for part in ["disk_low:", "build-small", "65 GB free", "75 GB asked"] {
        assert!(full.contains(part), "{full}");
    }
    // A writer still to build takes its room on the same drive.
    let writers = [unbuilt(
        work_disks::worktree_root(&work).join("run-a"),
        &build,
    )];
    let full = drives.below_floor(&lookup, &writers, 50 * GB).unwrap();
    assert!(full.contains("65 GB free, 70 GB asked"), "{full}");
}

/// A start that a hold on its temp folder refuses takes no round-robin turn.
#[cfg(target_os = "linux")]
#[test]
fn a_start_refused_for_its_temp_folder_takes_no_round_robin_turn() {
    use crate::disk_pressure::{path_device, record};
    let dir = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir_in("/dev/shm").unwrap();
    let root = dir.path().canonicalize().unwrap();
    let held = path_device(temp.path()).unwrap();
    assert_ne!(
        held,
        path_device(&root).unwrap(),
        "the fixture needs two filesystems"
    );
    let drives = [root.join("a-large"), root.join("b-large")];
    for drive in &drives {
        std::fs::create_dir(drive).unwrap();
    }
    let list = std::env::join_paths(&drives).unwrap();
    let state = root.join("state");
    let lookup = |key: &str| match key {
        work_disks::WORKTREE_MOUNTS | cargo_build_target::BUILD_MOUNTS => Some(list.clone()),
        "PLANGRAPH_WORKTREE_DRIVE_POLICY" | "PLANGRAPH_BUILD_DRIVE_POLICY" => {
            Some(OsStr::new("round-robin:8:8").into())
        }
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        "TMPDIR" => Some(temp.path().as_os_str().to_owned()),
        _ => None,
    };
    let limits = crate::disk_pressure::Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap();
    record(&state, 100, [(held, 4 * GB)].into(), limits).unwrap();
    let probe = Mounts(drives.to_vec());
    let sample = |path: &Path| Ok(room(path));
    let refused =
        next_start(&lookup, &[], None, "fixture", Intent::Take, sample, &probe).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::StorageFull, "{refused}");
    assert!(!state.join("drive-selection").exists());
}

/// A work mount that cannot be read stays a fault even when its parent filesystem is held.
#[cfg(unix)]
#[test]
fn an_unreadable_work_mount_on_a_held_filesystem_stays_a_fault() {
    use crate::disk_pressure::{record, Limits};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mount = root.join("work-a");
    let state = root.join("state");
    let lookup = |key: &str| match key {
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        work_disks::WORKTREE_MOUNTS => Some(mount.clone().into_os_string()),
        _ => None,
    };
    let limits = Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap();
    record(&state, 100, [(1, 4 * GB)].into(), limits).unwrap();
    let sample = |_: &Path| -> io::Result<work_disks::DriveSpace> {
        Err(io::Error::other("work mount unavailable"))
    };
    let refused =
        select_work_drive_on(&lookup, &[], Intent::Take, sample, &|_: &Path| Some(1)).unwrap_err();
    let text = refused.to_string();
    assert!(text.contains("work mount unavailable"), "{text}");
    assert!(!text.contains("build hold"), "{text}");
}

/// A hold on the filesystem a relocated build folder lies on refuses the build, though the
/// mount that holds the link is not held.
#[cfg(target_os = "linux")]
#[test]
fn a_hold_on_a_relocated_build_folder_refuses_the_build() {
    use crate::disk_pressure::{admit_placement_with, path_device, record, Checkout, Limits};
    let dir = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir_in("/dev/shm").unwrap();
    let root = dir.path().canonicalize().unwrap();
    let held = path_device(far.path()).unwrap();
    let here = path_device(&root).unwrap();
    assert_ne!(held, here, "the fixture needs two filesystems");
    let primary = root.join("cargo-target");
    std::os::unix::fs::symlink(far.path(), &primary).unwrap();
    let state = root.join("state");
    let lookup = |key: &str| match key {
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        "TMPDIR" => Some(root.clone().into_os_string()),
        _ => None,
    };
    let placement = Placement {
        device: Some(here),
        ..Placement::legacy(primary)
    };
    let limits = Limits::new(5 * GB, 10 * GB, 15 * GB).unwrap();
    record(
        &state,
        100,
        [(here, 40 * GB), (held, 4 * GB)].into(),
        limits,
    )
    .unwrap();
    let refused = admit_placement_with(&lookup, &placement, Checkout::Absent("test")).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::StorageFull, "{refused}");
}
