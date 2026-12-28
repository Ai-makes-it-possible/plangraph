use super::{settings::read_space, *};
use std::{
    cell::Cell,
    fs::{self, File},
    time::Duration,
};

/// Return a space observation with a stable, deliberately historical timestamp.
fn reading(root: &Path, free: u64) -> VolumeReading {
    VolumeReading {
        device: root.metadata().unwrap().dev(),
        free,
        observed_at: 123,
    }
}

/// Read the backing file's filesystem and fail closed when it disappears.
#[test]
fn reads_the_outer_volume_and_propagates_a_missing_sample() {
    let fixture = tempfile::tempdir().unwrap();
    let mount = fixture.path().join("inner");
    let backing = fixture.path().join("outer/disk.vhdx");
    let end = Instant::now() + Duration::from_secs(5);
    let result = read_space(&mount, Some(&backing), end, |path| {
        assert_eq!(path, backing);
        Err(io::ErrorKind::NotFound.into())
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
}

/// A recent target, including test output, can be reclaimed only with positive idle evidence.
#[test]
fn fresh_output_requires_all_process_and_lock_evidence() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let target = root.join("test-target");
    fs::create_dir_all(target.join("debug")).unwrap();
    let lock = target.join("debug/.cargo-build-lock");
    File::create(&lock).unwrap();
    let bytes = target.as_os_str().as_encoded_bytes();
    for (open, args, unreadable) in [
        (vec![bytes], vec![], serde_json::json!({})),
        (vec![], vec![bytes], serde_json::json!({})),
        (vec![], vec![], serde_json::json!({"21":"unknown"})),
    ] {
        let inventory = HygieneInventory::decode(
            &serde_json::to_vec(&serde_json::json!({
                "version": 1, "cwds": [], "open_paths": open, "cargo_targets": args,
                "unreadable_processes": unreadable, "own_processes_complete": true
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(inventory.pressure_block(&target).is_some());
    }
    assert!(HygieneInventory::default()
        .pressure_block(&target)
        .is_none());
    let held = crate::cargo_cache::CacheLease::try_exclusive_file(File::open(lock).unwrap())
        .unwrap()
        .unwrap();
    let candidate = Candidate::new(target, root, SystemTime::UNIX_EPOCH).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let proof = measure(candidate, end).unwrap();
    assert!(proof.build_locks().is_err());
    drop(held);
    assert!(proof.build_locks().is_ok());
}

/// A late open restores the output or leaves its replacement eligible for ordinary cleanup.
#[test]
fn late_use_restores_and_crash_recovery_keeps_replacement() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let target = root.join("cargo-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("old"), "old").unwrap();
    let end = || Instant::now() + Duration::from_secs(30);
    let id = crate::disk_hygiene::file_identity(&fs::metadata(&target).unwrap());
    let refusal = |_: &Path| Err(io::Error::other("late open"));
    assert!(parked::remove(
        &target,
        id,
        false,
        false,
        end(),
        &mut Default::default(),
        refusal
    )
    .is_err());
    assert!(target.join("old").is_file());
    let saw_renamed = Cell::new(false);
    assert!(parked::remove(
        &target,
        id,
        false,
        false,
        end(),
        &mut Default::default(),
        |renamed| {
            saw_renamed.set(renamed.join("old").is_file());
            fs::create_dir(&target)?;
            fs::write(target.join("new"), "new")?;
            refusal(renamed)
        }
    )
    .is_err());
    assert!(saw_renamed.get());
    assert!(parked::pending(&target)
        .unwrap()
        .unwrap()
        .join("old")
        .is_file());
    let parked_output = parked::pending(&target).unwrap().unwrap();
    let drive = DriveLimits {
        mount: root.clone(),
        backing: None,
        alarm: None,
        cleanup: Some(10),
    };
    let run = |report: &mut HygieneReport, handled: &mut BTreeSet<PathBuf>| {
        reclaim_drive(
            &drive,
            [(target.as_path(), false)].into_iter(),
            report,
            &root.join("state"),
            end(),
            &|_| Ok(HygieneInventory::default()),
            &|_, _| Ok(None),
            &|_| Ok(reading(&root, 20)),
            &|| true,
            handled,
        )
        .unwrap();
    };
    let mut preview = HygieneReport::new(Duration::ZERO, true);
    run(&mut preview, &mut BTreeSet::new());
    let replacement = target.join("new");
    assert!(preview.summary.projected.covers(&parked_output));
    assert_eq!(preview.summary.projected.project(&replacement, 4096), 4096);
    assert_eq!(preview.summary.projected.preview().0.len(), 2);

    let mut handled = BTreeSet::new();
    run(&mut HygieneReport::new(Duration::ZERO, false), &mut handled);
    assert!(target.join("new").is_file());
    assert!(parked::pending(&target).unwrap().is_none());
    assert!(!handled.contains(&target), "{handled:?}");
}

/// Simulate a space increase only when the artifact is gone from both locations.
fn sample_artifact_space(target: &Path) -> io::Result<u64> {
    let present = (target.is_dir() && target.join("artifact").try_exists()?)
        || match parked::pending(target)? {
            Some(path) => path.join("artifact").try_exists()?,
            None => false,
        };
    Ok(if present { 7 } else { 20 })
}

/// The pressure pass reports the largest first and stops at the exact cleanup floor.
#[test]
fn review_largest_first_stops_and_logs_measured_space_at_floor() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let small = root.join("small");
    let large = root.join("large");
    for (path, size) in [(&large, 32768), (&small, 4096)] {
        fs::create_dir(path).unwrap();
        fs::write(path.join("artifact"), vec![0x5a; size]).unwrap();
    }
    let drive = DriveLimits {
        mount: root.clone(),
        backing: None,
        alarm: Some(10),
        cleanup: Some(20),
    };
    let run = |preview| {
        let mut report = HygieneReport::new(Duration::ZERO, preview);
        let mut handled = BTreeSet::new();
        reclaim_drive(
            &drive,
            [&small, &large]
                .into_iter()
                .map(|path| (path.as_path(), false)),
            &mut report,
            &root.join("state"),
            Instant::now() + Duration::from_secs(30),
            &|_| Ok(HygieneInventory::default()),
            &|_, _| Ok(None),
            &|_| sample_artifact_space(&large).map(|free| reading(&root, free)),
            &|| true,
            &mut handled,
        )
        .unwrap();
        if preview {
            assert!(handled.is_empty(), "{handled:?}");
            assert!(report.summary.projected.covers(&large));
        } else {
            assert_eq!(handled, BTreeSet::from([large.clone()]));
        }
        report
    };
    let mut preview = run(true);
    assert_eq!(preview.pressure_events().len(), 1);
    assert!(large.exists() && small.exists());
    assert!(preview.summary.alarm, "the preview did not reclaim space");
    assert_eq!(preview.summary.actions.len(), 1);
    assert!(preview.summary.actions[0].starts_with("would-remove"));
    assert!(preview.summary.actions[0].contains("large"));
    let mut report = run(false);
    assert!(!large.exists());
    assert!(small.exists());
    let actions = report.summary.actions.join("\n");
    assert!(actions.contains("large") && actions.contains("reason=outer_drive_pressure"));
    assert!(
        actions.contains("outer_free_before=7 outer_free_after=20"),
        "{actions}"
    );
    assert!(report.pressure_events().is_empty(), "{report:?}");
    assert!(!report.summary.alarm, "{report:?}");
}

/// A failed reading after removal leaves the drive's credit and last reading in the receipt.
#[test]
fn review_failed_final_sample_preserves_drive_credit() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let target = root.join("cargo-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("artifact"), [0x5a; 4096]).unwrap();
    let drive = DriveLimits {
        mount: root.clone(),
        backing: None,
        alarm: Some(10),
        cleanup: Some(20),
    };
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let error = reclaim_drive(
        &drive,
        [(target.as_path(), false)].into_iter(),
        &mut report,
        &root.join("state"),
        Instant::now() + Duration::from_secs(30),
        &|_| Ok(HygieneInventory::default()),
        &|_, _| Ok(None),
        &|_| {
            if sample_artifact_space(&target)? == 7 {
                Ok(reading(&root, 7))
            } else {
                Err(io::ErrorKind::TimedOut.into())
            }
        },
        &|| true,
        &mut BTreeSet::new(),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(!target.exists());
    assert!(report.summary.freed_bytes > 0);
    let [row] = report.outer_drives.as_mut_slice() else {
        panic!("{report:?}");
    };
    assert_eq!(row.start_free_bytes, Some(7));
    assert_eq!(row.end_free_bytes, Some(7));
    assert_eq!(row.freed_bytes, report.summary.freed_bytes);
    // The timeout must retain the sample's timestamp, even when the receipt is written later.
    assert_eq!(row.take_observation(), Some((7, 123)));
    assert!(report.summary.actions[0].contains("outer_free_after=unavailable"));
}

/// A linked destination failure still credits the parked deletion and refreshes the alarm sample.
#[test]
fn review_link_destination_failure_reports_deleted_output() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let target = root.join("cargo-target");
    fs::create_dir(&target).unwrap();
    let artifact = target.join("artifact");
    fs::write(&artifact, [0x5a; 4096]).unwrap();
    let credit = artifact.metadata().unwrap().blocks() * 512;
    let shared = root.join("shared-artifact");
    fs::write(&shared, [0x2a; 4096]).unwrap();
    fs::hard_link(&shared, target.join("shared-artifact")).unwrap();
    let drive = DriveLimits {
        mount: root.clone(),
        backing: None,
        alarm: Some(10),
        cleanup: Some(20),
    };
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let device = root.metadata().unwrap().dev();
    report.devices.insert(
        device,
        Device::new(
            device,
            root.clone(),
            Some(7),
            Thresholds {
                alarm_free_bytes: 10,
                cleanup_free_bytes: 30,
            },
        ),
    );
    reclaim_drive(
        &drive,
        std::iter::once((target.as_path(), true)),
        &mut report,
        &root.join("state"),
        Instant::now() + Duration::from_secs(30),
        &|_| Ok(HygieneInventory::default()),
        &|item, _| {
            if item.path != target {
                assert_eq!(sample_artifact_space(&target)?, 7);
                // A regular file at the original name prevents reopening it as a directory.
                fs::write(&target, "replacement")?;
            }
            Ok(None)
        },
        &|_| sample_artifact_space(&target).map(|free| reading(&root, free)),
        &|| true,
        &mut BTreeSet::new(),
    )
    .unwrap();
    let parked = parked::pending(&target).unwrap().unwrap();
    assert!(!parked.join("artifact").exists());
    assert_eq!(fs::read(shared).unwrap(), [0x2a; 4096]);
    assert_eq!(fs::read_to_string(&target).unwrap(), "replacement");
    let error = io::Error::from_raw_os_error(libc::ENOTDIR).to_string();
    assert!(report.summary.skipped[0].contains(&error), "{report:?}");
    assert_eq!(report.devices[&device].freed_bytes, credit);
    assert_eq!(report.outer_drives[0].freed_bytes, credit);
    assert_eq!(report.outer_drives[0].end_free_bytes, Some(20));
    let action = &report.summary.actions[0];
    assert!(action.starts_with("partially-removed "), "{action}");
    assert!(action.contains("outer_free_before=7 outer_free_after=20"));
    report.sample_end(device, Ok(20), 0);
    let (receipt, queued) =
        report.persist(&root.join("state"), || panic!("unexpected pressure alert"));
    assert!(queued.is_ok(), "{queued:?}");
    assert!(receipt.is_ok(), "{receipt:?}");
    assert_eq!(report.summary.freed_bytes, credit);
    assert!(report.summary.error.is_none(), "{report:?}");
}

/// A concurrent release can reach the floor between ranking and the first removal.
#[test]
fn review_pressure_resamples_at_the_floor_before_removing() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let target = root.join("cargo-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("artifact"), "fixture").unwrap();
    let drive = DriveLimits {
        mount: root.clone(),
        backing: None,
        alarm: None,
        cleanup: Some(20),
    };
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let first = Cell::new(true);
    let mut handled = BTreeSet::new();
    reclaim_drive(
        &drive,
        std::iter::once((target.as_path(), false)),
        &mut report,
        &root.join("state"),
        Instant::now() + Duration::from_secs(30),
        &|_| Ok(HygieneInventory::default()),
        &|_, _| Ok(None),
        &|_| Ok(reading(&root, if first.replace(false) { 7 } else { 20 })),
        &|| true,
        &mut handled,
    )
    .unwrap();
    assert!(target.is_dir(), "{report:?}");
    assert!(handled.is_empty(), "{handled:?}");
    assert!(report.summary.actions.is_empty(), "{report:?}");
    assert_eq!(report.outer_drives[0].end_free_bytes, Some(20));
}

/// A nonregular lease record must return an error without waiting for a writer.
#[test]
fn review_pool_lease_rejects_nonregular_record_promptly() {
    const CHILD: &str = "PG_TEST_PRESSURE_LEASE_FIFO";
    if let Some(slot) = std::env::var_os(CHILD) {
        let slot = Path::new(&slot);
        assert!(crate::cargo_pool_trim::hygiene_slot_leased(slot, slot, true).is_err());
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let slot = fixture.path().join("slot-1");
    let lease = crate::cargo_pool::lease_file_path(&slot).unwrap();
    let name = std::ffi::CString::new(lease.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: name is a NUL-terminated path inside the private fixture.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            concat!(
                module_path!(),
                "::review_pool_lease_rejects_nonregular_record_promptly"
            )
            .trim_start_matches("pg_worker_core::"),
        ])
        .env(CHILD, &slot);
    let output = crate::host_command::capture(&mut command, Duration::from_secs(3)).unwrap();
    assert!(
        output.status.success()
            && output
                .stdout
                .windows(b"1 passed".len())
                .any(|bytes| bytes == b"1 passed"),
        "{output:?}"
    );
}
