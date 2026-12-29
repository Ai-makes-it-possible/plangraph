use super::*;
use pg_worker_core::{
    cargo_build_target::{MountProbe, BUILD_MOUNTS},
    disk_runtime::DiskSpace,
    work_disks::WORKTREE_MOUNTS,
    writer_start::{next_start, Intent},
};
use serde_json::json;
use std::{ffi::OsString, fs};

const GB: u64 = 1_000_000_000;

/// Mounted drives of 1000 GB each; only the one whose name ends in `-small` has 65 GB free.
struct Mounts(Vec<PathBuf>);

impl MountProbe for Mounts {
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        Ok(self.0.clone())
    }
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        let index = self.0.iter().position(|mount| path.starts_with(mount));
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
    let small = path.to_string_lossy().contains("-small");
    DiskSpace {
        free: if small { 65 * GB } else { 500 * GB },
        total: 1000 * GB,
    }
}

/// The feeder and native start use the capped floor on the same large work drive.
#[test]
fn feeder_and_native_start_agree_on_the_large_work_drive_floor() {
    use plangraph_cli::feeder::{next_drives, Env, Policy};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let [work, build, repo] = ["work", "build", "fixture-repo"].map(|name| root.join(name));
    let work_root = work_disks::worktree_root(&work);
    fs::create_dir_all(&work_root).unwrap();
    fs::create_dir(&build).unwrap();
    fs::create_dir(&repo).unwrap();
    let state = root.join("state");
    let own = json!({"run_id":"run-own","host":"fixture","repo":repo});
    let env = Env::from([
        (WORKTREE_MOUNTS.into(), work.to_str().unwrap().into()),
        (BUILD_MOUNTS.into(), build.to_str().unwrap().into()),
    ]);
    let lookup = |key: &str| env.get(key).map(OsString::from);
    let probe = Mounts(vec![build.clone()]);
    let choices = |free: u64| {
        let sample = |_: &Path| {
            Ok(DiskSpace {
                free: free * GB,
                total: 1800 * GB,
            })
        };
        let question = next_drives(&env, "fixture", &[], &Policy::default(), sample, &probe);
        let start = start_drives_with(
            &state,
            &mut own.clone(),
            None,
            root.join("default"),
            |unbuilt, pin, record| {
                let host = record["host"].as_str().unwrap_or("local");
                next_start(&lookup, unbuilt, pin, host, Intent::Take, sample, &probe)
            },
        );
        (question, start)
    };

    let (question, start) = choices(100);
    let asked = question.unwrap();
    let (checkout, placed) = start.unwrap();
    assert_eq!(asked.work.unwrap().0, work_root);
    assert_eq!(checkout, work_root.join("fixture-repo/runs/run-own"));
    assert_eq!(asked.build.unwrap(), placed);

    let (question, start) = choices(59);
    let refused = question.unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::StorageFull);
    let reason = refused.to_string();
    assert!(reason.contains("59 GB free, 60 GB asked"), "{reason}");
    assert_eq!(start.unwrap_err(), reason);
}

/// Beside one unbuilt writer the first drive of the order has no room: the starting run takes
/// its work directory and its build drive on the second.
#[test]
fn a_native_start_takes_the_second_drive_when_the_first_has_too_little_room() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let drives = [root.join("a-small"), root.join("b-large")];
    for drive in &drives {
        fs::create_dir_all(work_disks::worktree_root(drive)).unwrap();
    }
    let repo = root.join("fixture-repo");
    fs::create_dir(&repo).unwrap();
    let state = root.join("state");
    let record = |id: &str, fields: Value| {
        let mut row = json!({"run_id":id,"role":"implement","status":"running","host":"fixture","repo":repo,
            "cargo_build":{"mount":drives[0]}});
        for (key, value) in fields.as_object().unwrap() {
            row[key] = value.clone();
        }
        let run = state.join("runs").join(id);
        fs::create_dir_all(&run).unwrap();
        fs::write(run.join("record.json"), row.to_string()).unwrap();
        row
    };
    let own = record("run-own", json!({}));
    let list: OsString = std::env::join_paths(&drives).unwrap();
    let lookup = |key: &str| match key {
        WORKTREE_MOUNTS | BUILD_MOUNTS => Some(list.clone()),
        "PLANGRAPH_WORKTREE_DRIVE_POLICY" | "PLANGRAPH_BUILD_DRIVE_POLICY" => {
            Some(OsString::from("ordered:8:8"))
        }
        _ => None,
    };
    let start = || {
        start_drives_with(
            &state,
            &mut own.clone(),
            None,
            root.join("default"),
            |unbuilt, pin, record| {
                let host = record["host"].as_str().unwrap_or("local");
                let probe = Mounts(drives.to_vec());
                let sample = |path: &Path| Ok(room(path));
                next_start(&lookup, unbuilt, pin, host, Intent::Take, sample, &probe)
            },
        )
        .unwrap()
    };
    let (work, build) = start();
    assert!(work.starts_with(&drives[0]), "{}", work.display());
    assert_eq!(
        work,
        work_disks::worktree_root(&drives[0]).join("fixture-repo/runs/run-own")
    );
    assert!(work.parent().unwrap().is_dir());
    assert_eq!(build.mount.as_ref(), Some(&drives[0]));
    // A finished first check and another computer's run add nothing.
    record("run-checked", json!({"first_check_ended":true}));
    record("run-older", json!({"fast_checks":{"status":"passed"}}));
    record("run-elsewhere", json!({"overflow_remote":true}));
    assert!(start().0.starts_with(&drives[0]));
    record("run-unbuilt", json!({}));
    let (work, build) = start();
    assert!(work.starts_with(&drives[1]), "{}", work.display());
    assert!(work.ends_with("run-own"));
    assert_eq!(build.mount.as_ref(), Some(&drives[1]));
}

/// The work drive has 65 GB free and the one unbuilt writer builds on another drive.
#[test]
fn a_native_start_is_refused_beside_an_unbuilt_writer_that_builds_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let [work, build] = ["work-small", "build-large"].map(|name| root.join(name));
    fs::create_dir_all(work_disks::worktree_root(&work)).unwrap();
    fs::create_dir(&build).unwrap();
    let repo = root.join("fixture-repo");
    fs::create_dir(&repo).unwrap();
    let state = root.join("state");
    let own = json!({"run_id":"run-own","host":"fixture","repo":repo});
    let lookup = |key: &str| match key {
        WORKTREE_MOUNTS => Some(work.clone().into_os_string()),
        BUILD_MOUNTS => Some(build.clone().into_os_string()),
        _ => None,
    };
    let start = || {
        start_drives_with(
            &state,
            &mut own.clone(),
            None,
            root.join("default"),
            |unbuilt, pin, record| {
                let host = record["host"].as_str().unwrap_or("local");
                let probe = Mounts(vec![build.clone()]);
                let sample = |path: &Path| Ok(room(path));
                next_start(&lookup, unbuilt, pin, host, Intent::Take, sample, &probe)
            },
        )
    };
    assert!(start().is_ok());
    let run = state.join("runs/run-unbuilt");
    fs::create_dir_all(&run).unwrap();
    let row = json!({"run_id":"run-unbuilt","role":"implement","status":"running",
        "cwd":work_disks::worktree_root(&work).join("run-unbuilt"),
        "cargo_build":{"mount":build}});
    fs::write(run.join("record.json"), row.to_string()).unwrap();
    let full = start().unwrap_err();
    for part in ["work-small", "65 GB free", "80 GB asked"] {
        assert!(full.contains(part), "{full}");
    }
}

/// Of two starts that name no drive yet the earlier one counts for the later one alone, so
/// both cannot refuse each other; a record that cannot be read refuses and is named.
#[test]
fn a_native_start_counts_an_earlier_start_and_refuses_an_unreadable_record() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let write = |id: &str, row: &str| {
        let run = state.join("runs").join(id);
        fs::create_dir_all(&run).unwrap();
        fs::write(run.join("record.json"), row).unwrap();
    };
    let starting = |id: &str, started: u64| {
        let row = json!({"run_id":id,"role":"implement","status":"running","started":started});
        write(id, &row.to_string());
        row
    };
    let first = starting("run-bfirst", 10);
    let second = starting("run-asecond", 20);
    let tied = starting("run-ctied", 20);
    let count = |own: &Value| unbuilt_writers(&state, Some(own)).unwrap().len();
    assert_eq!((count(&first), count(&second), count(&tied)), (0, 1, 2));
    assert_eq!(unbuilt_writers(&state, None).unwrap().len(), 3);
    // A writer that has its drives counts whenever it started.
    let row = json!({"run_id":"run-dlate","role":"implement","status":"running","started":30,
        "cwd":"/fixture/drive/run-dlate"});
    write("run-dlate", &row.to_string());
    assert_eq!(count(&first), 1);
    write("run-ebroken", "{");
    let refused = unbuilt_writers(&state, Some(&first)).unwrap_err();
    assert_eq!(refused, "disk_low: run record run-ebroken cannot be read");
}

/// Sample CPU before drive selection and publication, with the admission lock held throughout.
/// An earlier timestamp published after another start's scan still sees its disk reservation.
#[test]
fn start_scans_and_publishes_drives_under_the_same_admission_lock() {
    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path();
    let late_path = state.join("runs/run-late/record.json");
    let early_path = state.join("runs/run-early/record.json");
    let mut late = json!({"run_id":"run-late","role":"implement","status":"running","started":20});
    let mut early =
        json!({"run_id":"run-early","role":"implement","status":"running","started":10});
    let mount = state.join("build-small");
    let lock_path = state.join(pg_spawnd::state::WRITER_ADMISSION_LOCK);
    let choose = |others: &[Unbuilt], _: Option<&Placement>, _: &str| {
        let size = room(&mount);
        let demand = work_disks::start_demand(
            size.total,
            others.len(),
            work_disks::HIGH_WATER_FREE_PERCENT,
        );
        if size.free < demand {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "disk_low: fixture drive",
            ));
        }
        Ok(Drives {
            work: None,
            build: Some(Placement {
                mount: Some(mount.clone()),
                ..Default::default()
            }),
        })
    };
    let cpu_checked = std::cell::Cell::new(false);
    fs::create_dir_all(late_path.parent().unwrap()).unwrap();
    fs::write(&late_path, late.to_string()).unwrap();
    reserve_drives_with(
        state,
        &late_path,
        &mut late,
        None,
        state.join("late"),
        |others, pin, record| {
            let host = record["host"].as_str().unwrap_or("local");
            assert!(others.is_empty());
            assert!(cpu_checked.get());
            assert!(pg_worker_core::lockfile::try_lock(&lock_path)
                .unwrap()
                .is_none());
            choose(others, pin, host)
        },
        || {
            assert!(pg_worker_core::lockfile::try_lock(&lock_path)
                .unwrap()
                .is_none());
            assert!(
                pg_spawnd::record_file::read_json(&late_path).unwrap()["cargo_build"].is_null()
            );
            cpu_checked.set(true);
            Ok(())
        },
    )
    .unwrap();

    fs::create_dir_all(early_path.parent().unwrap()).unwrap();
    fs::write(&early_path, early.to_string()).unwrap();
    assert_eq!(
        reserve_drives_with(
            state,
            &early_path,
            &mut early,
            None,
            state.join("early"),
            |others, pin, record| choose(others, pin, record["host"].as_str().unwrap_or("local")),
            || Ok(()),
        )
        .unwrap_err(),
        "disk_low: fixture drive"
    );
}

/// A CPU refusal leaves both round-robin cursors and the project directories alone.
#[test]
fn cpu_refusal_leaves_drive_selection_unchanged() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let state = root.join("state");
    let repo = root.join("fixture-repo");
    fs::create_dir(&repo).unwrap();
    let drives = [root.join("a-large"), root.join("b-large")];
    for drive in &drives {
        fs::create_dir_all(work_disks::worktree_root(drive)).unwrap();
    }
    let list = std::env::join_paths(&drives).unwrap();
    let lookup = |key: &str| match key {
        WORKTREE_MOUNTS | BUILD_MOUNTS => Some(list.clone()),
        "PLANGRAPH_WORKTREE_DRIVE_POLICY" | "PLANGRAPH_BUILD_DRIVE_POLICY" => {
            Some(OsString::from("round-robin:8:8"))
        }
        "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
        _ => None,
    };
    let choose = |others: &[Unbuilt], pin: Option<&Placement>, host: &str| {
        let probe = Mounts(drives.to_vec());
        next_start(
            &lookup,
            others,
            pin,
            host,
            Intent::Take,
            |path| Ok(room(path)),
            &probe,
        )
    };
    choose(&[], None, "fixture").unwrap();
    let cursors =
        ["worktree.cursor", "build.cursor"].map(|name| state.join("drive-selection").join(name));
    let previous = cursors.each_ref().map(|path| fs::read(path).unwrap());
    let mut record = json!({"run_id":"run-cpu","host":"fixture","repo":repo});
    let path = state.join("runs/run-cpu/record.json");
    let reason = reserve_drives_with(
        &state,
        &path,
        &mut record,
        None,
        root.join("default"),
        |others, pin, record| choose(others, pin, record["host"].as_str().unwrap_or("local")),
        || Err("cpu_short: fixture".into()),
    )
    .unwrap_err();
    assert_eq!(reason, "cpu_short: fixture");
    assert_eq!(
        cursors.each_ref().map(|path| fs::read(path).unwrap()),
        previous
    );
    for drive in &drives {
        assert!(!work_disks::worktree_root(drive)
            .join("fixture-repo")
            .exists());
    }
    assert!(!path.exists());
}

/// A cancellation during disk selection prevents a stale request from reserving drives.
#[test]
fn native_start_preserves_cancellation_during_reservation() {
    use pg_worker_core::run::lifecycle;

    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path();
    let path = state.join("runs/run-cancelled/record.json");
    let mut record = json!({"run_id":"run-cancelled","run_kind":"native-codex",
        "role":"implement","status":"running","started":10});
    lifecycle::publish(state, &path, &record).unwrap();
    let mut cancelled = record.clone();
    cancelled["status"] = json!("cancelled");
    cancelled["exit_code"] = json!(1);
    cancelled["ended"] = json!(11);

    let result = reserve_drives_with(
        state,
        &path,
        &mut record,
        None,
        state.join("worktree"),
        |_, _, _| {
            lifecycle::publish_cancellation_projection(&path, &cancelled).unwrap();
            Ok(Drives {
                work: None,
                build: Some(Placement::default()),
            })
        },
        || Ok(()),
    );
    assert_eq!(result.unwrap_err(), "native startup cancelled");
    assert_eq!(pg_spawnd::record_file::read_json(&path).unwrap(), cancelled);
    assert_eq!(lifecycle::page(state, 0).unwrap()["next_cursor"], 2);
}

/// A cancellation after drive publication survives the refusal from the startup snapshot.
#[test]
fn native_start_preserves_cancellation_during_refusal() {
    use pg_worker_core::run::lifecycle;

    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path();
    let path = state.join("runs/run-cancelled/record.json");
    let reserved = json!({"run_id":"run-cancelled","run_kind":"native-codex",
        "role":"implement","status":"running","started":10,
        "cwd":state.join("worktree"),"cargo_build":Placement::default()});
    lifecycle::publish(state, &path, &reserved).unwrap();
    let mut cancelled = reserved.clone();
    cancelled["status"] = json!("cancelled");
    cancelled["exit_code"] = json!(1);
    cancelled["ended"] = json!(11);
    lifecycle::publish(state, &path, &cancelled).unwrap();

    let result =
        super::super::commands::refuse_start(reserved, &path, 8, "reservation lost".into());
    assert_eq!(pg_spawnd::record_file::read_json(&path).unwrap(), cancelled);
    assert_eq!(result.unwrap_err(), "native startup cancelled");
}

/// Standalone checks and queued writers reserve no disk space, even when they arrived first.
#[test]
fn a_native_start_does_not_reserve_space_for_queued_writers_or_standalone_checks() {
    let state = tempfile::tempdir().unwrap();
    for (id, fields) in [
        ("run-affected", json!({"run_kind":"affected-tests"})),
        ("run-check", json!({"role":"check"})),
        ("run-legacy", json!({})),
        ("run-queued", json!({"role":"implement","status":"queued"})),
    ] {
        let mut row = json!({"run_id":id,"status":"running","started":10});
        row.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let run = state.path().join("runs").join(id);
        fs::create_dir_all(&run).unwrap();
        fs::write(run.join("record.json"), row.to_string()).unwrap();
    }
    let own = json!({"run_id":"run-own","role":"implement","status":"running","started":20});
    assert_eq!(
        unbuilt_writers(state.path(), Some(&own)).unwrap(),
        [Unbuilt::default()]
    );
}
