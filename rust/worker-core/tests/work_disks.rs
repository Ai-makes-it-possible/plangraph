use pg_worker_core::disk_runtime::DiskSpace;
use pg_worker_core::work_disks::{select_with, worktree_disk_with};
use std::{ffi::OsStr, io, path::Path};

/// Worktree admission measures the containing mount and rejects a root-only path.
#[cfg(unix)]
#[test]
fn worktree_subdirectory_uses_the_containing_mount() {
    use pg_worker_core::work_disks::{mounted_space_before, worktree_root};
    let temp = tempfile::tempdir().unwrap();
    let mount = temp.path().join("drive");
    let folder = mount.join("storage");
    let unmounted = temp.path().join("empty-drive/storage");
    for path in [&folder, &unmounted] {
        std::fs::create_dir_all(worktree_root(path)).unwrap();
    }
    let bin = temp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    pg_worker_core::executable_test_support::write_ready_script(
        &bin,
        "mountpoint",
        &format!("#!/bin/sh\n[ \"$3\" = '{}' ] || exit 32\n", mount.display()),
    );
    let space = mounted_space_before(&folder, None, Some(bin.as_os_str())).unwrap();
    let expected = pg_worker_core::disk_runtime::disk_space(&mount).unwrap();
    assert_eq!(space.total, expected.total);
    assert!(space.free.abs_diff(expected.free) < 64 << 20);
    let reason = mounted_space_before(&unmounted, None, Some(bin.as_os_str())).unwrap_err();
    assert_eq!(reason.to_string(), "work mount unavailable");
    let linked = mount.join("link");
    std::os::unix::fs::symlink(&folder, &linked).unwrap();
    for invalid in [&linked, Path::new("storage")] {
        let error = mounted_space_before(invalid, None, Some(bin.as_os_str())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}

#[cfg(target_os = "linux")]
mod builds {
    use super::*;
    use pg_worker_core::cargo_build_target as build;
    use std::{cell::Cell, env::join_paths, fs, os::unix::fs::symlink, path::PathBuf};

    const GIB: u64 = 1 << 30;

    struct Probe {
        mounts: Vec<PathBuf>,
        free: Cell<[u64; 2]>,
        total: Cell<u64>,
        inode: Cell<u64>,
        samples: Cell<usize>,
    }

    impl build::MountProbe for Probe {
        fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
            Ok(self.mounts.clone())
        }

        fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
            let name = path.file_name().and_then(OsStr::to_str).unwrap_or("");
            let mounted = self
                .mounts
                .iter()
                .any(|mount| path.starts_with(mount) && !mount.ends_with("bind"))
                || name == "unlisted";
            Ok((u64::from(mounted), self.inode.get()))
        }

        fn writable(&self, path: &Path, _: bool) -> bool {
            !path.ends_with("read-only")
        }

        fn sample(&self, path: &Path) -> io::Result<DiskSpace> {
            self.samples.set(self.samples.get() + 1);
            Ok(DiskSpace {
                free: self.free.get()[usize::from(path.ends_with("build-b"))],
                total: self.total.get(),
            })
        }
    }

    fn fixture() -> (tempfile::TempDir, Probe) {
        let temp = tempfile::tempdir().unwrap();
        let mounts = ["build-a", "build-b"].map(|name| temp.path().join(name));
        for mount in &mounts {
            fs::create_dir(mount).unwrap();
        }
        (
            temp,
            Probe {
                mounts: mounts.into(),
                free: Cell::new([15 * GIB, 30 * GIB]),
                total: Cell::new(100 * GIB),
                inode: Cell::new(7),
                samples: Cell::new(0),
            },
        )
    }

    fn resolve(
        probe: &Probe,
        list: Option<&OsStr>,
        percent: Option<&str>,
        pin: Option<&build::Placement>,
    ) -> io::Result<build::Placement> {
        let legacy = || Ok(PathBuf::from("/legacy"));
        build::resolve_with(list, percent.map(OsStr::new), pin, legacy, probe)
    }

    /// Checks without Cargo can keep a legacy placement whose ancestor is a regular file.
    #[test]
    fn legacy_placement_accepts_a_cache_below_a_non_directory_ancestor() {
        let (temp, probe) = fixture();
        let ancestor = temp.path().join("no-cargo");
        fs::write(&ancestor, "regular file").unwrap();
        let target = ancestor.join("target");
        let placement = build::resolve_with(None, None, None, || Ok(target.clone()), &probe)
            .expect("legacy placement can be recorded without allocating a Cargo directory");
        assert_eq!(placement, build::Placement::legacy(target));
        assert_eq!(probe.samples.get(), 0);
    }

    #[test]
    fn build_target_chooses_greatest_free_bytes_and_pins_choice() {
        let (_temp, probe) = fixture();
        let list = join_paths(&probe.mounts).unwrap();
        let admit = || resolve(&probe, Some(&list), None, None).unwrap();
        let pin = admit();
        assert_eq!(pin.primary, probe.mounts[1].join("plangraph/cargo-target"));
        assert_eq!(probe.samples.get(), 2);
        probe.free.set([40 * GIB, 15 * GIB]);
        let other = admit();
        assert_eq!(other.mount.as_ref(), Some(&probe.mounts[0]));
        assert_eq!(resolve(&probe, Some(&list), None, Some(&pin)).unwrap(), pin);
        assert_eq!(probe.samples.get(), 5);
        probe.free.set([30 * GIB, 30 * GIB]);
        assert_eq!(admit().primary, other.primary);

        // Exercise descriptor-anchored slot allocation under the saved synthetic mount.
        let directory = |path: &Path| {
            assert!(path.starts_with(pin.mount.as_ref().unwrap()));
            fs::create_dir_all(path)?;
            fs::File::open(path).map(Some)
        };
        let acquire = |run| {
            pg_worker_core::cargo_pool::acquire_check_slot_with(
                &pin.primary,
                2,
                run,
                None,
                directory,
            )
        };
        let lease = acquire("pinned").unwrap();
        assert_eq!(
            lease.path,
            probe.mounts[1].join("plangraph/cargo-target-pool/slot-1")
        );
        assert!(lease.exclusive());
        assert!(!probe.mounts[0].join("plangraph").exists());
        let full = acquire("full").unwrap_err();
        assert_eq!(full.kind(), std::io::ErrorKind::WouldBlock);
        assert!(!pin.primary.exists());
    }

    /// Cargo keeps its layout below the configured folder and samples its containing mount.
    #[test]
    fn build_target_samples_the_containing_filesystem_for_a_folder_and_its_pin() {
        let (_temp, mut probe) = fixture();
        let folder = probe.mounts[1].join("storage");
        fs::create_dir(&folder).unwrap();
        let list = join_paths([&folder]).unwrap();
        let pin = resolve(&probe, Some(&list), None, None).unwrap();
        assert_eq!(pin.primary, folder.join("plangraph/cargo-target"));
        assert_eq!(pin.free_bytes, Some(30 * GIB));

        probe.free.set([15 * GIB, 4 * GIB]);
        assert_eq!(
            resolve(&probe, Some(&list), None, Some(&pin))
                .unwrap_err()
                .kind(),
            io::ErrorKind::StorageFull,
        );
        probe.mounts.pop();
        let error = resolve(&probe, Some(&list), None, Some(&pin)).unwrap_err();
        assert!(
            error.to_string().contains("pinned work mount unavailable"),
            "{error}"
        );
    }

    /// Only a measured shortage can trigger the release's cache-reclaim retry.
    #[test]
    fn build_target_reports_every_mount_below_floor() {
        let (_temp, probe) = fixture();
        let list = join_paths(&probe.mounts).unwrap();
        let admit = |percent| resolve(&probe, Some(&list), percent, None);
        let (a, b) = (probe.mounts[0].display(), probe.mounts[1].display());
        probe.free.set([4 * GIB, 8 * GIB]);
        let low = admit(None).unwrap_err();
        assert_eq!(low.kind(), std::io::ErrorKind::StorageFull);
        assert_eq!(low.to_string(), format!("disk_low: no work mount meets 5 GiB and 10% free ({a}: 4294967296 of 107374182400 bytes free; {b}: 8589934592 of 107374182400 bytes free)"));
        for (percent, reason) in [
            ("ten", "invalid free percentage"),
            ("0", "free percentage must be in 1..=99"),
            ("100", "free percentage must be in 1..=99"),
        ] {
            assert_eq!(
                admit(Some(percent)).unwrap_err().to_string(),
                format!("disk_low: {reason}")
            );
        }
        probe.free.set([5 * GIB, 10 * GIB]);
        assert_eq!(admit(None).unwrap().mount.as_ref(), Some(&probe.mounts[1]));
        probe.total.set(50 * GIB);
        probe.free.set([5 * GIB, 4 * GIB]);
        assert_eq!(admit(None).unwrap().mount.as_ref(), Some(&probe.mounts[0]));
    }

    #[test]
    fn build_target_skips_dangling_non_mount_and_unwritable_entries() {
        let (temp, mut probe) = fixture();
        let [link, plain, bind, unlisted, read_only] =
            ["link", "plain", "bind", "unlisted", "read-only"].map(|name| temp.path().join(name));
        symlink(temp.path().join("missing"), &link).unwrap();
        for directory in [&plain, &bind, &unlisted, &read_only] {
            fs::create_dir(directory).unwrap();
        }
        probe.mounts.extend([bind.clone(), read_only.clone()]);
        let valid = &probe.mounts[0];
        let list = join_paths([&link, &plain, &bind, &unlisted, &read_only, valid, valid]).unwrap();
        let pin = resolve(&probe, Some(&list), None, None).unwrap();
        let expected = [
            (&link, "work mount unavailable"),
            (&plain, "work mount is not a separate filesystem"),
            (&bind, "work mount is not a separate filesystem"),
            (&unlisted, "work mount is not a separate filesystem"),
            (&read_only, "work mount is not writable"),
        ];
        let skipped = pin
            .skipped
            .iter()
            .map(|row| (&row.mount, row.reason.as_deref().unwrap()));
        assert!(skipped.eq(expected));
        assert_eq!(pin.samples.as_ref().unwrap().len(), 6);
        assert_eq!(probe.samples.get(), 1);
        for directory in [&plain, &bind, &unlisted, &read_only, valid] {
            assert_eq!(directory.read_dir().unwrap().count(), 0);
        }
        probe.inode.set(8);
        let error = resolve(&probe, Some(&list), None, Some(&pin)).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "disk_low: pinned work mount unavailable: {}",
                valid.display()
            )
        );
    }

    #[test]
    fn build_target_uses_legacy_env_only_without_list() {
        let (temp, probe) = fixture();
        let root = temp.path();
        for list in [None, Some(OsStr::new(""))] {
            for config in [None, Some(OsStr::new("relative/target"))] {
                let legacy = || pg_worker_core::cargo_cache::shared_target_from(config, root, root);
                let expected = config.unwrap_or(OsStr::new(".cache/plangraph/cargo-target"));
                let placement = build::resolve_with(list, None, None, legacy, &probe).unwrap();
                assert_eq!(placement.primary, root.join(expected));
                assert!(placement.samples.is_none() && placement.mount.is_none());
            }
        }
        assert!(resolve(&probe, Some(OsStr::new("relative::/")), None, None).is_err());
        assert_eq!(probe.samples.get(), 0);
    }
}

#[test]
fn configured_selection_returns_the_largest_worktree_root_and_reports_every_refusal() {
    let mounts = std::env::join_paths(["/small", "/large"]).unwrap();
    let gib = 1 << 30;
    let sample = |path: &Path| {
        Ok(DiskSpace {
            free: if path == Path::new("/small") {
                10 * gib
            } else {
                20 * gib
            },
            total: 100 * gib,
        })
    };
    let (root, space) = worktree_disk_with(Some(&mounts), None, sample)
        .unwrap()
        .unwrap();
    assert_eq!(root, Path::new("/large/plangraph/worktrees"));
    assert_eq!(space.free, 20 * gib);
    let error = worktree_disk_with(Some(&mounts), Some(OsStr::new("21")), sample)
        .unwrap_err()
        .to_string();
    assert_eq!(error, "disk_low: no work mount meets 5 GiB and 21% free (/small: 10737418240 of 107374182400 bytes free; /large: 21474836480 of 107374182400 bytes free)");
}

#[test]
fn chooses_largest_eligible_mount_and_names_failures() {
    const GIB: u64 = 1 << 30;
    let mounts = [
        Path::new("/build-a"),
        Path::new("/build-b"),
        Path::new("/build-c"),
    ];
    let sample = |path: &Path| match path.to_str().unwrap() {
        "/build-a" => Ok(DiskSpace {
            free: 45 * GIB,
            total: 500 * GIB,
        }),
        "/build-b" => Ok(DiskSpace {
            free: 30 * GIB,
            total: 100 * GIB,
        }),
        _ => Err(io::Error::other("mount unavailable")),
    };
    assert_eq!(select_with(&mounts, 10, sample).unwrap().0, mounts[1]);
    let error = select_with(&[mounts[0], mounts[2]], 10, sample)
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("disk_low:"), "{error}");
    assert!(
        error.contains("/build-a") && error.contains("/build-c"),
        "{error}"
    );
}

#[test]
fn project_work_root_has_one_directory_per_checkout_kind() {
    use pg_worker_core::work_disks::{project_root, CheckoutKind};
    let host = Path::new("/fixture/plangraph/worktrees");
    for (kind, expected) in [
        (CheckoutKind::Runs, "runs"),
        (CheckoutKind::Clones, "clones"),
        (CheckoutKind::Trains, "trains"),
        (CheckoutKind::Review, "review"),
    ] {
        assert_eq!(
            project_root(host, "example-project", kind).unwrap(),
            host.join("example-project").join(expected)
        );
    }
    for project in ["", "..", "/escape", "a/b", "a\\b", "C:escape"] {
        assert!(project_root(host, project, CheckoutKind::Runs).is_err());
    }
}

#[test]
fn outside_inventory_includes_clones_and_linked_checkouts() {
    use pg_worker_core::{
        git::git,
        work_disks::{outside_work_root, outside_work_roots},
    };
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("managed");
    let inside = root.join("test-project/clones/inside");
    let clone = fixture.path().join("legacy/clone");
    let linked = fixture.path().join("legacy/linked");
    for path in [&inside, &clone] {
        std::fs::create_dir_all(path).unwrap();
        git(path, &["init", "-q"]).unwrap();
    }
    git(
        &clone,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "fixture",
            "--allow-empty",
        ],
    )
    .unwrap();
    git(
        &clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            linked.to_str().unwrap(),
        ],
    )
    .unwrap();

    assert_eq!(
        outside_work_root(&root, &[fixture.path().to_path_buf()]).unwrap(),
        [
            clone.canonicalize().unwrap(),
            linked.canonicalize().unwrap()
        ]
    );
    assert_eq!(
        outside_work_roots(&[root, linked.clone()], &[fixture.path().to_path_buf()]).unwrap(),
        [clone.canonicalize().unwrap()]
    );
}

#[test]
fn a_registered_project_with_dots_uses_a_single_work_root_component() {
    use pg_worker_core::work_disks::{project_root, CheckoutKind};
    let root = Path::new("/fixture/worktrees");
    let profile = pg_worker_core::host_profile::HostProfile::parse(
        r#"host = "fixture-worker"
[checkouts]
"example.project" = "/fixture/checkout"
"#,
    )
    .unwrap();
    assert_eq!(
        profile.checkout_for_origin("https://example.invalid/fixture/example.project.git"),
        Some(("example.project", "/fixture/checkout"))
    );
    assert_eq!(
        project_root(root, "Example.Project", CheckoutKind::Review).unwrap(),
        root.join("example.project/review")
    );
    for project in [".", "..", "project.", "a/../outside", "a\\b"] {
        assert!(
            project_root(root, project, CheckoutKind::Review).is_err(),
            "{project}"
        );
    }
}

include!("work_disks/admission.rs");
include!("work_disks/start_demand.rs");
