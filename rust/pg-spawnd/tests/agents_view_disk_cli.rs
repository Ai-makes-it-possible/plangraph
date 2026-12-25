//! The disk numbers, held against the work drive that writer admission reads.
#![cfg(target_os = "linux")]
mod agents_view_support;
use agents_view_support::*;
use pg_worker_core::disk_runtime::{disk_space, DiskSpace};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// A home with one mounted work drive below it, and the search path that says so.
fn with_drive(home: &Path) -> (PathBuf, String) {
    computer(home, "box-a", "");
    let drive = home.canonicalize().unwrap().join("drive");
    fs::create_dir_all(drive.join("plangraph/worktrees")).unwrap();
    let search = mounted(home, &[&drive]);
    (drive, search)
}

/// The command `args` with the drive variables of a host environment file.
fn on_drives(home: &Path, search: &str, args: &[&str], drives: &[(&str, String)]) -> Command {
    let mut command = command(home, search);
    command.args(args).envs(drives.iter().map(|(k, v)| (k, v)));
    command
}

/// The published disk numbers, and whether admission's own drive selection accepts a drive.
fn disk_and_admission(home: &Path, search: &str, drives: &[(&str, String)]) -> (Value, bool) {
    let view = ["agents-view", "--json", "--local"];
    let data = printed(on_drives(home, search, &view, drives));
    let admitted = finished(on_drives(home, search, &["host", "work-disk"], drives));
    (
        data["hosts"][0]["resources"]["disk_gb"].clone(),
        admitted.status.success(),
    )
}

/// What a new start asks to stay free on a drive beside `unbuilt` writers: 60 GB and 20 GB for
/// each of them, and no more than 15 percent of the drive.
fn asked(disk: DiskSpace, unbuilt: u64) -> u64 {
    let share = (u128::from(disk.total) * 15).div_ceil(100) as u64;
    (60_000_000_000 + unbuilt * 20_000_000_000).min(share)
}

/// The limit of a drive that keeps `bytes` free.
fn allowed(disk: DiskSpace, bytes: u64) -> f64 {
    tenth(disk.total.saturating_sub(bytes) as f64 / GIB)
}

#[test]
fn the_limit_is_the_floor_and_the_free_share_of_the_admission_drive() {
    let home = tempfile::tempdir().unwrap();
    let (drive, search) = with_drive(home.path());
    let space = disk_space(&drive).unwrap();
    let mounts = ("PLANGRAPH_WORKTREE_MOUNTS", drive.display().to_string());
    let policy = |floor| {
        (
            "PLANGRAPH_WORKTREE_DRIVE_POLICY",
            format!("ordered:{floor}"),
        )
    };

    // A floor above what a start asks stays the limit. The fixture has one writer that has not
    // built yet.
    let (disk, _) = disk_and_admission(home.path(), &search, &[mounts.clone(), policy(100)]);
    assert_eq!(disk["total"], tenth(space.total as f64 / GIB));
    let kept = asked(space, 1).max(100 << 30);
    assert_eq!(disk["allowed"], allowed(space, kept));

    // A free share that the drive does not have: admission refuses it, so there is no headroom.
    let share = ("PLANGRAPH_DISK_MIN_FREE_PERCENT", "99".to_owned());
    let drives = [mounts.clone(), policy(1), share];
    let (disk, admitted) = disk_and_admission(home.path(), &search, &drives);
    assert!(!admitted);
    let kept = (u128::from(space.total) * 99).div_ceil(100) as u64;
    assert_eq!(disk["allowed"], allowed(space, kept));
    assert!(disk["used"].as_f64().unwrap() > disk["allowed"].as_f64().unwrap());

    // A new start asks its demand, however low the floor of the drive is; a drive list without
    // a policy or a set percentage asks the same.
    for drives in [vec![mounts.clone()], vec![mounts.clone(), policy(1)]] {
        let (disk, _) = disk_and_admission(home.path(), &search, &drives);
        assert_eq!(
            disk["allowed"],
            allowed(space, asked(space, 1).max(5 << 30))
        );
    }

    // Without the writer of the fixture its room is not asked for.
    fs::remove_dir_all(home.path().join("state/runs/run-writer")).unwrap();
    let (disk, _) = disk_and_admission(home.path(), &search, std::slice::from_ref(&mounts));
    assert_eq!(
        disk["allowed"],
        allowed(space, asked(space, 0).max(5 << 30))
    );

    // A record that cannot be read may be a writer's, so no number is given.
    let broken = home.path().join("state/runs/run-broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("record.json"), "{").unwrap();
    let (disk, _) = disk_and_admission(home.path(), &search, &[mounts]);
    assert_eq!(disk, json!({"used":null,"allowed":null,"total":null}));
}

#[test]
fn a_missing_drive_gives_no_disk_numbers() {
    let home = tempfile::tempdir().unwrap();
    let (drive, search) = with_drive(home.path());
    let absent = drive.with_file_name("absent");
    let unmounted = drive.with_file_name("unmounted");
    fs::create_dir_all(unmounted.join("plangraph/worktrees")).unwrap();
    let unknown = json!({"used":null,"allowed":null,"total":null});
    for missing in [&absent, &unmounted] {
        let mounts = ("PLANGRAPH_WORKTREE_MOUNTS", missing.display().to_string());
        let (disk, admitted) = disk_and_admission(home.path(), &search, &[mounts]);
        assert!(!admitted);
        assert_eq!(disk, unknown, "{}", missing.display());
    }
    // A pinned policy looks at the first drive only.
    let list = format!("{}:{}", absent.display(), drive.display());
    let drives = [
        ("PLANGRAPH_WORKTREE_MOUNTS", list.clone()),
        ("PLANGRAPH_WORKTREE_DRIVE_POLICY", "pinned:1:1".to_owned()),
    ];
    assert_eq!(disk_and_admission(home.path(), &search, &drives).0, unknown);
    let drives = [
        ("PLANGRAPH_WORKTREE_MOUNTS", list),
        ("PLANGRAPH_WORKTREE_DRIVE_POLICY", "ordered:1:1".to_owned()),
    ];
    let (disk, admitted) = disk_and_admission(home.path(), &search, &drives);
    assert!(admitted);
    let space = disk_space(&drive).unwrap();
    assert_eq!(
        disk["allowed"],
        allowed(space, asked(space, 1).max(5 << 30))
    );
}

#[test]
fn the_profiled_drive_list_stands_in_where_the_process_has_none() {
    let home = tempfile::tempdir().unwrap();
    let (drive, search) = with_drive(home.path());
    computer(
        home.path(),
        "box-a",
        &format!(
            "[[drives]]\npath = '{}'\nroles = ['worktree']\norder = 1\nmin_free_gb = 90\n",
            drive.display()
        ),
    );
    let data = view(home.path(), &search, &["--json", "--local"]);
    let space = disk_space(&drive).unwrap();
    assert_eq!(
        data["hosts"][0]["resources"]["disk_gb"]["allowed"],
        allowed(space, asked(space, 1).max(90 << 30))
    );
    fs::remove_dir_all(drive.join("plangraph")).unwrap();
    let data = view(home.path(), &search, &["--json", "--local"]);
    assert_eq!(
        data["hosts"][0]["resources"]["disk_gb"]["total"],
        Value::Null
    );
}

#[test]
fn the_inventory_takes_no_turn_of_a_round_robin_policy() {
    let home = tempfile::tempdir().unwrap();
    let (drive, search) = with_drive(home.path());
    let drives = [
        ("PLANGRAPH_WORKTREE_MOUNTS", drive.display().to_string()),
        (
            "PLANGRAPH_WORKTREE_DRIVE_POLICY",
            "round-robin:1".to_owned(),
        ),
    ];
    let view = ["agents-view", "--json", "--local"];
    let data = printed(on_drives(home.path(), &search, &view, &drives));
    let disk = &data["hosts"][0]["resources"]["disk_gb"];
    assert!(disk["allowed"].as_f64().is_some(), "{data}");
    let cursor = walk(home.path())
        .into_iter()
        .find(|path| path.ends_with("worktree.cursor"));
    assert_eq!(cursor, None);
}

/// Every file below `root`.
fn walk(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .flat_map(|path| {
            if path.is_dir() && !path.is_symlink() {
                walk(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}

#[test]
fn the_drive_variables_of_the_spawner_come_from_the_user_manager() {
    let home = tempfile::tempdir().unwrap();
    computer(home.path(), "box-a", "");
    let drive = home.path().canonicalize().unwrap().join("work drive");
    fs::create_dir_all(drive.join("plangraph/worktrees")).unwrap();
    let search = mounted(home.path(), &[&drive]);
    let space = disk_space(&drive).unwrap();
    // The manager quotes a value with a space, and holds names that are none of the disk's.
    let mut lines = vec![
        format!("PLANGRAPH_WORKTREE_MOUNTS=$'{}'", drive.display()),
        "PLANGRAPH_WORKTREE_DRIVE_POLICY=ordered:100".to_owned(),
        "PLANGRAPH_HOST_NAME=elsewhere".to_owned(),
        "OTHER_TOKEN=never-printed".to_owned(),
    ];
    manager(home.path(), &lines);
    let args = ["agents-view", "--json", "--local"];
    let output = finished(on_drives(home.path(), &search, &args, &[]));
    let printed = String::from_utf8(output.stdout).unwrap();
    let data: Value = serde_json::from_str(&printed).unwrap();
    let resources = &data["hosts"][0]["resources"];
    let kept = asked(space, 1).max(100 << 30);
    assert_eq!(resources["disk_gb"]["allowed"], allowed(space, kept));
    assert!(
        resources["memory_gb"]["allowed"].as_f64().is_some(),
        "{data}"
    );
    for private in ["never-printed", "work drive", "elsewhere"] {
        assert!(!printed.contains(private), "{private}: {printed}");
    }
    // A free share from the manager is applied as admission applies it.
    lines.push("PLANGRAPH_DISK_MIN_FREE_PERCENT=99".to_owned());
    manager(home.path(), &lines);
    let data = view(home.path(), &search, &args[1..]);
    let disk = &data["hosts"][0]["resources"]["disk_gb"];
    assert!(disk["used"].as_f64().unwrap() > disk["allowed"].as_f64().unwrap());
    // A process that has disk variables of its own asks no manager.
    let own = [
        ("PLANGRAPH_WORKTREE_MOUNTS", drive.display().to_string()),
        ("PLANGRAPH_WORKTREE_DRIVE_POLICY", "ordered:90".to_owned()),
    ];
    let data = self::printed(on_drives(home.path(), &search, &args, &own));
    let disk = &data["hosts"][0]["resources"]["disk_gb"];
    let kept = asked(space, 1).max(90 << 30);
    assert_eq!(disk["allowed"], allowed(space, kept));
}

/// A host profile with one work drive; `vhdx` names the Windows file behind a WSL disk.
fn drive_profile(drive: &Path, vhdx: Option<&str>) -> String {
    let mut profile = format!(
        "[[drives]]\npath = '{}'\nroles = ['worktree']\norder = 1\nmin_free_gb = 1\n",
        drive.display()
    );
    if let Some(vhdx) = vhdx {
        profile.push_str(&format!("[drives.wsl]\nvhdx = '{vhdx}'\ntask = 'disk'\n"));
    }
    profile
}

/// The drive is measured, not stored: a Linux inside Windows names the Windows drive behind the
/// work drive that the measurement chose, here and over ssh, and no other computer names one.
#[test]
fn the_windows_drive_behind_the_chosen_work_drive_is_published() {
    let near = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir().unwrap();
    let (drive, search) = with_drive(near.path());
    let limited = |search: &str, args: &[&str]| {
        let data = view(near.path(), search, args);
        data["hosts"].as_array().unwrap().clone()
    };
    let local = ["--json", "--local"];
    for (vhdx, letter) in [(Some(r"q:\wsl\work.vhdx"), Some("Q:")), (None, None)] {
        computer(near.path(), "box-a", &drive_profile(&drive, vhdx));
        let host = limited(&search, &local)[0].clone();
        assert_eq!(host["limited_by_drive"].as_str(), letter, "{host}");
        assert_eq!(host.get("limited_by_drive").is_some(), letter.is_some());
    }
    // The other computer measures its own drive, and its answer carries it.
    let far_drive = agents_view_support::drive(far.path(), "far-drive");
    let profile = drive_profile(&far_drive, Some(r"E:\wsl\far.vhdx"));
    computer(far.path(), "far", &profile);
    mounted(near.path(), &[&drive, &far_drive]);
    let search = ssh_to(near.path(), far.path(), "");
    let written = limited(&search, &["--json", "--write"]);
    assert_eq!(written[1]["limited_by_drive"], "E:", "{written:?}");
    assert!(written[0].get("limited_by_drive").is_none());
    let published = limited(&search, &["--publish"]);
    assert_eq!(published[1]["limited_by_drive"], "E:", "{published:?}");
}
