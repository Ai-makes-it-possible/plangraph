use super::*;
use crate::{
    disk_hygiene::{HygieneInventory, Layout, StatedThresholds},
    disk_runtime,
};
use std::{
    os::unix::fs::{symlink, MetadataExt},
    time::{Duration, Instant},
};

/// A malformed Cargo lock must protect ordinary candidates under the same target.
#[test]
fn review_unverifiable_build_lock_blocks_ordinary_cleanup() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let target = root.join("cargo-target");
    fs::create_dir_all(target.join("debug")).unwrap();
    let artifact = target.join("debug/artifact");
    fs::write(&artifact, "fixture").unwrap();
    std::os::unix::fs::symlink("artifact", target.join("debug/.cargo-build-lock")).unwrap();
    let drive = DriveLimits {
        mount: root.clone(),
        backing: None,
        alarm: None,
        cleanup: Some(20),
    };
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let mut handled = BTreeSet::new();
    reclaim_drive(
        &drive,
        std::iter::once((target.as_path(), false)),
        &mut report,
        &root.join("state"),
        Instant::now() + Duration::from_secs(30),
        &|_| Ok(HygieneInventory::default()),
        &|_, _| Ok(None),
        &|_| {
            Ok(super::super::VolumeReading {
                device: root.metadata()?.dev(),
                free: 7,
                observed_at: 0,
            })
        },
        &|| true,
        &mut handled,
    )
    .unwrap();
    assert!(artifact.is_file());
    let error = io::Error::from_raw_os_error(libc::ELOOP).to_string();
    assert!(report.summary.skipped[0].contains(&error), "{report:?}");
    assert!(handled.iter().any(|path| artifact.starts_with(path)));
}

/// A special file elsewhere in a target cannot disqualify a safe child from ordinary cleanup.
#[test]
fn failed_whole_target_measurement_leaves_ordinary_descendants_eligible() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let target = root.join("cargo-target");
    let owned_child = target.join("debug");
    fs::create_dir_all(&owned_child).unwrap();
    let fifo = std::ffi::CString::new(target.join("fifo").as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: The path is terminated and inside the private fixture.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let drive = DriveLimits {
        mount: root.clone(),
        backing: None,
        alarm: None,
        cleanup: Some(20),
    };
    let mut report = HygieneReport::new(Duration::ZERO, true);
    let mut handled = BTreeSet::new();
    reclaim_drive(
        &drive,
        [(target.as_path(), false)].into_iter(),
        &mut report,
        &root.join("state"),
        Instant::now() + Duration::from_secs(30),
        &|_| Ok(HygieneInventory::default()),
        &|_, _| Ok(None),
        &|_| {
            Ok(super::super::VolumeReading {
                device: root.metadata()?.dev(),
                free: 7,
                observed_at: 0,
            })
        },
        &|| true,
        &mut handled,
    )
    .unwrap();
    assert!(report.summary.skipped[0].contains("pressure measurement"));
    assert!(!handled.iter().any(|path| owned_child.starts_with(path)));
}

/// A missing outer sample leaves its target eligible for inner-device and cap cleanup.
#[test]
fn review_failed_initial_sample_leaves_target_for_ordinary_cleanup() {
    let fixture = tempfile::tempdir().unwrap();
    let mount = fixture.path().canonicalize().unwrap();
    let target = mount.join("cargo-target");
    fs::create_dir(&target).unwrap();
    let drives = [DriveLimits {
        mount: mount.clone(),
        backing: None,
        alarm: None,
        cleanup: Some(20),
    }];
    let mut targets = Targets::for_drives(&drives).unwrap();
    targets.add(target.clone());
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let handled = crate::reap_journal::with_inventory(Some(vec![]), || {
        targets.reclaim(
            &drives,
            &mut report,
            &mount.join("state"),
            &Budget::new(Instant::now(), &Instant::now),
            &ReclaimChecks {
                protection: &|_, _| Ok(None),
                inventory: &|_| Ok(HygieneInventory::default()),
                space: &disk_runtime::disk_usage,
            },
        )
    });
    assert!(target.is_dir());
    assert!(report
        .summary
        .error
        .as_deref()
        .unwrap()
        .contains("outer free space unavailable"));
    assert!(handled.is_empty(), "{handled:?}");
}

/// An unsafe parking folder leaves other targets discoverable and is reported only on a configured pool.
#[test]
fn pressure_ignores_parking_outside_configured_mounts() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let repo = root.join("repo");
    crate::git::git(&root, &["init", "--quiet", "repo"]).unwrap();
    let primary = root.join("cargo-target");
    let pool = crate::cargo_pool::pool_root(&primary).unwrap();
    let slot = pool.join("slot-1");
    fs::create_dir_all(&slot).unwrap();
    symlink(&slot, pool.join(parked::PARK)).unwrap();

    let mount = root.join("configured");
    let target = mount.join("cargo-target");
    fs::create_dir_all(&target).unwrap();
    let layout = Layout {
        repo: &repo,
        roots: &[],
        scratch: &[],
        shared: &[primary.clone(), target.clone()],
        home: &root,
        cache: None,
        shm: None,
        cap: 1,
    };
    for configured in [false, true] {
        let drives = [mount.clone()]
            .into_iter()
            .chain(configured.then(|| pool.clone()))
            .map(|mount| DriveLimits {
                mount,
                backing: None,
                alarm: None,
                cleanup: Some(1),
            })
            .collect::<Vec<_>>();
        let mut targets = Targets::for_drives(&drives).unwrap();
        let mut report = HygieneReport::new(Duration::ZERO, true);
        layout
            .discover_with_build_mounts(
                &mut report,
                &Budget::new(Instant::now(), &Instant::now),
                StatedThresholds::default(),
                crate::disk_runtime::disk_space,
                None,
                (&[], &[]),
                Some(&primary),
                None,
                &[],
                Some(&mut targets),
            )
            .unwrap();
        let mut expected = BTreeMap::from([(target.clone(), false)]);
        if configured {
            expected.insert(slot.clone(), false);
        }
        assert_eq!(targets.paths, expected);
        assert_eq!(
            report.summary.skipped.iter().any(|row| {
                row.starts_with(&pool.display().to_string())
                    && row.contains("unsafe pressure parking folder")
            }),
            configured,
            "{report:?}"
        );
    }
}

/// Pool discovery recovers a vacant slot below a configured mount at the pool root.
#[test]
fn pressure_recovers_parked_pool_slot_below_nested_mount() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let repo = root.join("repo");
    crate::git::git(&root, &["init", "--quiet", "repo"]).unwrap();
    let primary = root.join("cargo-target");
    let pool = crate::cargo_pool::pool_root(&primary).unwrap();
    let slot = pool.join("slot-1");
    fs::create_dir_all(&slot).unwrap();
    let id = crate::disk_hygiene::file_identity(&slot.metadata().unwrap());
    let end = Instant::now() + Duration::from_secs(30);
    assert!(std::panic::catch_unwind(|| {
        parked::remove(
            &slot,
            id,
            false,
            false,
            end,
            &mut Default::default(),
            |_| panic!("interrupt after parking"),
        )
    })
    .is_err());
    assert!(!slot.exists());
    assert!(parked::pending(&slot).unwrap().is_some());

    let drives = [root.clone(), pool.clone()].map(|mount| DriveLimits {
        mount,
        backing: None,
        alarm: None,
        cleanup: Some(1),
    });
    let mut targets = Targets::for_drives(&drives).unwrap();
    let layout = Layout {
        repo: &repo,
        roots: &[],
        scratch: &[],
        shared: &[primary.clone(), pool.clone()],
        home: &root,
        cache: None,
        shm: None,
        cap: 1,
    };
    layout
        .discover_with_build_mounts(
            &mut HygieneReport::new(Duration::ZERO, true),
            &Budget::new(Instant::now(), &Instant::now),
            StatedThresholds::default(),
            crate::disk_runtime::disk_space,
            None,
            (&[], &[]),
            Some(&primary),
            None,
            &[],
            Some(&mut targets),
        )
        .unwrap();
    assert!(!targets.paths.contains_key(&pool));
    assert_eq!(targets.paths.get(&slot), Some(&false));
}

/// Under pressure, a mount shared as a target stays while its nested target is removed.
#[test]
fn pressure_keeps_shared_nested_mount_and_reclaims_its_child_target() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let mount = root.join("nested-mount");
    let target = mount.join("cargo-target");
    fs::create_dir_all(&target).unwrap();
    let sentinel = mount.join("keep");
    fs::write(&sentinel, "mount data").unwrap();
    fs::write(target.join("artifact"), [0x5a; 4096]).unwrap();
    let drives = [root.clone(), mount.clone()].map(|mount| DriveLimits {
        mount,
        backing: None,
        alarm: None,
        cleanup: Some(u64::MAX),
    });
    let mut targets = Targets::for_drives(&drives).unwrap();
    targets.include_shared(&[mount.clone(), target.clone()], &[], &[]);
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let handled = crate::reap_journal::with_inventory(Some(vec![root.clone(), mount]), || {
        targets.reclaim(
            &drives,
            &mut report,
            &root.join("state"),
            &Budget::new(Instant::now(), &Instant::now),
            &ReclaimChecks {
                protection: &|_, _| Ok(None),
                inventory: &|_| Ok(HygieneInventory::default()),
                space: &crate::disk_runtime::disk_usage,
            },
        )
    });
    assert_eq!(fs::read_to_string(sentinel).unwrap(), "mount data");
    assert!(!target.exists(), "{report:?}");
    assert_eq!(handled, BTreeSet::from([target]));
    assert!(report.summary.skipped.is_empty(), "{report:?}");
    assert_eq!(report.outer_drives[0].freed_bytes, 0);
    assert!(report.outer_drives[1].freed_bytes > 0);
}

/// Deduplicating the mounted primary must preserve a separately linked test target.
#[test]
fn mounted_shared_also_keeps_the_linked_test_target() {
    let home = tempfile::tempdir().unwrap();
    let mount = home.path().canonicalize().unwrap().join("work");
    let primary = mount.join("cargo-target");
    let test = mount.join("test-output");
    fs::create_dir_all(&primary).unwrap();
    fs::create_dir(&test).unwrap();
    let link = home.path().join("pg-target-po");
    symlink(&test, &link).unwrap();
    let mut targets = Targets::for_drives(&[DriveLimits {
        mount: mount.clone(),
        backing: None,
        alarm: None,
        cleanup: Some(23),
    }])
    .unwrap();
    targets.include_shared(
        &[primary.clone(), link.clone()],
        &[BuildRoot {
            mount,
            primary: primary.clone(),
            device: 0,
            inode: 0,
            writable: true,
        }],
        &[],
    );
    assert_eq!(
        targets.paths,
        BTreeMap::from([(primary, false), (test.clone(), true)])
    );
    let id = crate::disk_hygiene::file_identity(&test.metadata().unwrap());
    let end = || std::time::Instant::now() + std::time::Duration::from_secs(30);
    assert!(std::panic::catch_unwind(|| {
        parked::remove(
            &test,
            id,
            false,
            true,
            end(),
            &mut Default::default(),
            |_| panic!("interrupt after parking"),
        )
    })
    .is_err());
    assert!(!link.exists());
    assert_eq!(
        targets.pending_shared_destination(&link),
        Some(test.clone())
    );
    parked::remove(
        &test,
        id,
        true,
        true,
        end(),
        &mut Default::default(),
        |_| Ok(()),
    )
    .unwrap();
    assert!(
        link.is_dir(),
        "the next build must be able to resolve the configured alias"
    );
    assert!(parked::pending(&test).unwrap().is_none());
}
