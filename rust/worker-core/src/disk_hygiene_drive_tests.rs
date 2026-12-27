use super::{settings::read_space, *};
use std::{
    cell::Cell,
    fs::{self, File},
    time::Duration,
};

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

/// An open after rename restores the original, or saves the parked tree for the next pass.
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
    assert!(parked::remove(&target, id, false, false, end(), refusal).is_err());
    assert!(target.join("old").is_file());
    let saw_renamed = Cell::new(false);
    assert!(parked::remove(&target, id, false, false, end(), |renamed| {
        saw_renamed.set(renamed.join("old").is_file());
        fs::create_dir(&target)?;
        fs::write(target.join("new"), "new")?;
        refusal(renamed)
    })
    .is_err());
    assert!(saw_renamed.get());
    assert!(parked::pending(&target)
        .unwrap()
        .unwrap()
        .join("old")
        .is_file());
    parked::remove(&target, id, true, false, end(), |_| Ok(())).unwrap();
    assert!(target.join("new").is_file());
    assert!(parked::pending(&target).unwrap().is_none());
}

/// The pressure pass reports the largest first and stops after measuring adequate outer space.
#[test]
fn largest_first_stops_and_logs_measured_space() {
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
            &|_| Ok(if large.exists() { 7 } else { 24 }),
            &|| true,
        )
        .unwrap();
        report
    };
    let preview = run(true);
    assert!(large.exists() && small.exists());
    assert_eq!(preview.summary.actions.len(), 1);
    assert!(preview.summary.actions[0].starts_with("would-remove"));
    assert!(preview.summary.actions[0].contains("large"));
    let report = run(false);
    assert!(!large.exists());
    assert!(small.exists());
    let actions = report.summary.actions.join("\n");
    assert!(actions.contains("large") && actions.contains("reason=outer_drive_pressure"));
    assert!(
        actions.contains("outer_free_before=7 outer_free_after=24"),
        "{actions}"
    );
}
