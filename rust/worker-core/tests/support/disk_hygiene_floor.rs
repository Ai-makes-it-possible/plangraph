//! Cleanup floors that the disk-hygiene fixtures state themselves, so that no result depends on the
//! free space of the computer that runs them.
use pg_worker_core::disk_runtime::DiskSpace;
use std::{io, path::Path};

/// The disk sample of an in-process pass: nothing is free on a filesystem of 1 PiB, so the pass is
/// below its cleanup floor and no fixture's removals, real or projected, reach it.
#[allow(dead_code)] // Each test crate uses the helper that fits the way it runs the pass.
pub fn full_disk(_: &Path) -> io::Result<DiskSpace> {
    Ok(DiskSpace {
        free: 0,
        total: 1 << 50,
    })
}

/// Put a CLI pass below its cleanup floor. `--cleanup-free-bytes` counts up to half of the
/// filesystem only, so hold the device in the pressure ledger of `state`: a held device is cleaned
/// up to the resume line, set here less than 1 GiB under the filesystem's size, with the lower lines at
/// 1 and 2 GiB so that a small filesystem's resume line stays above them. A ledger already
/// there is replaced.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub fn hold_below_floor(command: &mut std::process::Command, state: &Path) {
    use pg_worker_core::{disk_pressure, disk_runtime::disk_space};
    use std::{collections::BTreeMap, fs, os::unix::fs::MetadataExt};

    fs::create_dir_all(state).unwrap();
    match fs::remove_file(state.join("disk-build-pressure.json")) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => panic!("{error}"),
        _ => {}
    }
    let device = fs::metadata(state).unwrap().dev();
    let limits = disk_pressure::Limits::new(1, 2, 3).unwrap();
    disk_pressure::record(state, 1, BTreeMap::from([(device, 1)]), limits).unwrap();
    let space = disk_space(state).unwrap();
    let resume_gib = space.total.saturating_sub(1) >> 30;
    assert!(
        space.free < resume_gib << 30,
        "less than 1 GiB of the fixture filesystem is in use: {space:?}"
    );
    command
        .env("PG_DISK_FLOOR_GIB", "1")
        .env("PG_DISK_HOLD_GIB", "2")
        .env("PG_DISK_RESUME_GIB", resume_gib.to_string());
}
