/// Verify admission through both relocated pool and per-run target directories.
#[cfg(target_os = "linux")]
#[test]
fn mounted_build_readiness_checks_relocated_pool_and_run_targets() {
    use pg_worker_core::cargo_build_target as build;
    use std::{fs, os::unix::fs::symlink, path::PathBuf};

    struct Mount(Vec<PathBuf>);
    impl build::MountProbe for Mount {
        fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
            Ok(self.0.clone())
        }
        fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
            let device = self.0.iter().position(|mount| path.starts_with(mount));
            Ok((device.map_or(0, |i| i as u64 + 1), 1))
        }
        fn writable(&self, _: &Path, _: bool) -> bool {
            true
        }
        fn sample(&self, _: &Path) -> io::Result<DiskSpace> {
            Ok(DiskSpace {
                free: 20 << 30,
                total: 40 << 30,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let disks = Mount(vec![dir.path().join("disk-a"), dir.path().join("disk-b")]);
    let pool = disks.0[0].join("plangraph/cargo-target-pool");
    fs::create_dir_all(&pool).unwrap();
    let run = pool.join("run-example");
    symlink(&run, &run).unwrap();
    let admit = || {
        build::resolve_with(
            Some(disks.0[0].as_os_str()),
            None,
            None,
            || unreachable!(),
            &disks,
        )
    };
    let error = admit().unwrap_err().to_string();
    assert!(
        error.contains("symlink loop") && error.contains("run-example"),
        "{error}"
    );
    let legacy = || {
        build::resolve_with(
            None,
            None,
            None,
            || Ok(disks.0[0].join("plangraph/cargo-target")),
            &disks,
        )
    };
    let error = legacy().unwrap_err().to_string();
    assert!(error.contains("symlink loop"), "{error}");

    fs::remove_file(&run).unwrap();
    let moved_pool = disks.0[1].join("cache/cargo-target-pool");
    fs::create_dir_all(&moved_pool).unwrap();
    fs::remove_dir(&pool).unwrap();
    symlink(&moved_pool, &pool).unwrap();
    let moved_run = disks.0[0].join("old/run-example");
    fs::create_dir_all(&moved_run).unwrap();
    symlink(&moved_run, &run).unwrap();
    assert!(admit().is_ok());
    assert!(legacy().is_ok());
    let primary = disks.0[0].join("plangraph/cargo-target");
    let lease = pg_worker_core::cargo_run_target::acquire_at(
        &primary,
        &moved_pool,
        &moved_run,
        "run-example",
        0,
    )
    .unwrap();
    assert_eq!(lease.path, moved_run);
    assert!(pg_worker_core::cargo_cache::try_exclusive_lease(&moved_run)
        .unwrap()
        .is_none());
    drop(lease);

    fs::create_dir(moved_run.join(".git")).unwrap();
    fs::write(moved_run.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let error = admit().unwrap_err().to_string();
    assert!(error.contains("overlaps a checkout"), "{error}");
}

/// Ordered worktree admission picks the first usable mount and pinned admission refuses fallback.
#[test]
fn profile_order_is_used_for_worktree_admission() {
    use pg_worker_core::{host_profile::Selection, work_disks::worktree_disk_with_rule};
    let mounts = std::env::join_paths(["/first", "/second", "/third"]).unwrap();
    let sample = |path: &Path| {
        let free = match path.to_str().unwrap() {
            "/first" => 4,
            "/second" => 40,
            _ => 60,
        };
        Ok(DiskSpace {
            free: free << 30,
            total: 100 << 30,
        })
    };
    let (root, _) = worktree_disk_with_rule(Some(&mounts), None, Selection::Ordered, sample)
        .unwrap()
        .unwrap();
    assert_eq!(root, Path::new("/second/plangraph/worktrees"));
    assert!(worktree_disk_with_rule(Some(&mounts), None, Selection::Pinned, sample).is_err());
}
/// An unreadable allowed drive cannot turn an excluded drive's shortage into StorageFull.
#[cfg(unix)]
#[test]
fn unavailable_mount_and_excluded_mount_do_not_trigger_reclaim() {
    let seen = std::cell::Cell::new(0);
    let error = pg_worker_core::work_disks::worktree_disk_with_policy(
        Some(std::ffi::OsStr::new("/unavailable:/excluded")),
        None,
        Some(std::ffi::OsStr::new("pinned:5:5")),
        |_| {
            seen.set(seen.get() + 1);
            if seen.get() == 1 {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "fixture unreadable",
                ))
            } else {
                Ok(pg_worker_core::disk_runtime::DiskSpace {
                    free: 0,
                    total: 100 << 30,
                })
            }
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Other);
    assert_eq!(seen.get(), 1);
    assert!(error.to_string().contains("fixture unreadable"));
}
