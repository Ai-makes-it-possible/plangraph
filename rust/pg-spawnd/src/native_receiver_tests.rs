use super::*;
use pg_worker_core::{
    cargo_build_target::{MountProbe, BUILD_MOUNTS},
    disk_runtime::DiskSpace,
    host_profile::HostProfile,
    work_disks::WORKTREE_MOUNTS,
};
use std::{cell::Cell, ffi::OsString, fs};

/// Scratch filesystems with independent identities and ample guest space.
struct Mounts(PathBuf);

impl MountProbe for Mounts {
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        Ok(vec![self.0.clone()])
    }
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        Ok((u64::from(path == self.0), 1))
    }
    fn writable(&self, _: &Path, _: bool) -> bool {
        true
    }
    fn sample(&self, _: &Path) -> io::Result<DiskSpace> {
        Ok(DiskSpace {
            total: 500 << 30,
            free: 300 << 30,
        })
    }
}

/// A later effective work mount wins when the first backing disk is full. A drop
/// at final recheck neither publishes the selected mounts nor advances either cursor.
#[test]
fn native_reservation_uses_overrides_and_rechecks_exact_backing_before_publish() {
    for loses_room in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let [first, second, build, repo] =
            ["first", "second", "ssd", "fixture-repo"].map(|name| root.path().join(name));
        for mount in [&first, &second] {
            fs::create_dir_all(work_disks::worktree_root(mount)).unwrap();
        }
        fs::create_dir(&build).unwrap();
        fs::create_dir(&repo).unwrap();
        let state = root.path().join("state");
        fs::create_dir(&state).unwrap();
        let path = state.join("runs/run-placement/record.json");
        let profile: HostProfile = serde_json::from_value(json!({
            "host":"fixture",
            "drives":[
                {"path":first,"order":1,"roles":["worktree"],"wsl":{"vhdx":"X:\\test\\first.vhdx","task":"fixture"}},
                {"path":second,"order":2,"roles":["worktree"],"wsl":{"vhdx":"Y:\\folder\\second.vhdx","task":"fixture"}},
                {"path":build,"order":3,"roles":["build"],"ssd":true}
            ]
        })).unwrap();
        let mounts = std::env::join_paths([&first, &second]).unwrap();
        let lookup = |key: &str| match key {
            WORKTREE_MOUNTS => Some(mounts.clone()),
            BUILD_MOUNTS => Some(build.clone().into_os_string()),
            "PLANGRAPH_WORKTREE_DRIVE_POLICY" => Some(OsString::from("round-robin:5:5")),
            "PLANGRAPH_BUILD_DRIVE_POLICY" => Some(OsString::from("round-robin:5")),
            "PLANGRAPH_SPAWN_STATE" => Some(state.clone().into_os_string()),
            _ => None,
        };
        let receiver = Receiver::new(&lookup, Some(&profile)).unwrap();
        let mut record = json!({"run_id":"run-placement","host":"fixture","repo":repo,
            "role":"implement","status":"running","started":1});
        let mount = Mounts(build.clone());
        let calls = Cell::new(0);
        let placed = reserve_drives_with(
            &state,
            &path,
            &mut record,
            None,
            state.join("default"),
            |others, pin, _| {
                let result = select_and_recheck(|exact| {
                    receiver.choose(
                        "fixture",
                        others,
                        pin,
                        exact,
                        &mount,
                        (
                            |path| mount.sample(path),
                            |file| {
                                if file.starts_with("X:")
                                    || file.to_string_lossy().ends_with("first.vhdx")
                                {
                                    return Ok(0);
                                }
                                assert!(file.to_string_lossy().ends_with("folder\\second.vhdx"));
                                let prior = calls.get();
                                calls.set(prior + 1);
                                Ok(if loses_room && prior != 0 {
                                    1
                                } else {
                                    140 << 30
                                })
                            },
                        ),
                    )
                })?;
                receiver.commit_turns()?;
                Ok(result)
            },
            || Ok(()),
        );
        assert_eq!(calls.get(), 2, "{placed:?}");
        let cursors = ["worktree.cursor", "build.cursor"]
            .map(|name| state.join("drive-selection").join(name));
        if loses_room {
            let reason = placed.unwrap_err();
            assert_eq!(
                pg_worker_core::admission::writer_capacity_reason(&reason),
                Some("disk_capacity")
            );
            let deferred = crate::lane_admit::failed_start_receipt(&record, &reason);
            assert_eq!(deferred["status"], "refused");
            assert_eq!(
                deferred["exit_code"],
                crate::native_writer_cpu::BATCH_EXIT_CODE
            );
            assert!(!path.exists());
            assert!(cursors.iter().all(|path| !path.exists()));
        } else {
            placed.unwrap();
            let saved = pg_spawnd::record_file::read_json(&path).unwrap();
            assert!(Path::new(saved["cwd"].as_str().unwrap()).starts_with(second));
            assert_eq!(saved["cargo_build"]["mount"], json!(build));
            assert!(cursors
                .iter()
                .all(|path| fs::read_to_string(path).unwrap() == "1"));
        }
    }
}
