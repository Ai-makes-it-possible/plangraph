//! Unprivileged process evidence exercises the normal per-tree removal boundary.
use super::{resolve_hygiene, scan_single_user_processes};
use crate::disk_hygiene::{
    reclaim_with_final_protection, Budget, Candidate, Device, HygieneReport, ReclaimChecks,
    Thresholds,
};
use std::{
    fs, io,
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant, SystemTime},
};

struct LiveChild(Child);

impl Drop for LiveChild {
    /// Stop the live fixture process on success or panic.
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Provide the accessible status and process paths of a synthetic other-UID task.
fn fixture_process(proc: &Path, pid: &str, uid: u32, cwd: &Path) -> PathBuf {
    let path = proc.join(pid);
    fs::create_dir_all(path.join("fd")).unwrap();
    fs::write(
        path.join("status"),
        format!("Uid:\t{uid}\t{uid}\t{uid}\t{uid}\nCapPrm:\t0000000000000000\n"),
    )
    .unwrap();
    fs::write(
        path.join("stat"),
        format!("{pid} (fixture) S {} 42\n", "0 ".repeat(18)),
    )
    .unwrap();
    fs::write(path.join("environ"), b"").unwrap();
    symlink(cwd, path.join("cwd")).unwrap();
    path
}

/// Keep the live own cwd, allocated Cargo target and two foreign references, and remove idle output.
#[test]
fn single_user_inventory_reclaims_idle_sibling() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let proc = root.join("proc");
    fs::create_dir(&proc).unwrap();
    let cutoff = SystemTime::now();
    let paths = ["cwd", "cargo", "foreign-cwd", "foreign-file", "idle"].map(|name| {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        let file = path.join("artifact");
        fs::write(&file, [1; 4096]).unwrap();
        let old = cutoff - Duration::from_secs(3600);
        fs::File::open(file).unwrap().set_modified(old).unwrap();
        fs::File::open(&path).unwrap().set_modified(old).unwrap();
        path
    });
    let child = LiveChild(
        Command::new("sleep")
            .arg("60")
            .current_dir(&paths[0])
            .env("CARGO_TARGET_DIR", &paths[1])
            .spawn()
            .unwrap(),
    );
    let pid = child.0.id().to_string();
    symlink(Path::new("/proc").join(&pid), proc.join(&pid)).unwrap();
    let foreign = fixture_process(&proc, "1", uid + 1, &paths[2]);
    symlink(paths[3].join("artifact"), foreign.join("fd/3")).unwrap();
    fs::create_dir(foreign.join("ns")).unwrap();
    fs::set_permissions(foreign.join("ns"), fs::Permissions::from_mode(0o000)).unwrap();
    let daemon = fixture_process(&proc, "2", 0, &root);
    fs::set_permissions(daemon.join("fd"), fs::Permissions::from_mode(0o000)).unwrap();

    let candidates = paths
        .each_ref()
        .map(|path| Candidate::new(path.clone(), root.clone(), cutoff).unwrap());
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let device = root.metadata().unwrap().dev();
    let mut disk = Device::new(device, root.clone(), Some(1), Thresholds::default());
    disk.cleanup_floor_bytes = 10;
    report.devices.insert(device, disk);
    let start = Instant::now();
    let inventory = |deadline| {
        resolve_hygiene(
            Err(io::ErrorKind::PermissionDenied.into()),
            || Err(io::Error::other("reader unsupported")),
            || scan_single_user_processes(&proc, deadline, uid),
        )
    };
    let protection = |_: &Candidate, _: Instant| Ok(None);
    let checks = ReclaimChecks {
        inventory: &inventory,
        protection: &protection,
        space: &|_| Ok(1),
    };
    let rows = inventory(start + Duration::from_secs(3)).unwrap();
    assert!(rows.degraded.is_none());
    assert!(rows
        .reader_notice
        .as_deref()
        .unwrap()
        .contains("reader unsupported"));
    let usable = reclaim_with_final_protection(
        &mut report,
        candidates.into(),
        &Budget::new(start, &Instant::now),
        &checks,
        &protection,
        Some(&root),
    );
    assert!(usable, "{report:?}");
    assert!(!paths[4].exists(), "{report:?}");
    for path in &paths[..4] {
        assert!(path.exists(), "{report:?}");
        assert!(
            report
                .kept
                .iter()
                .any(|row| row.path == *path && row.reason == "busy"),
            "{report:?}"
        );
    }
}

/// Missing evidence from a live own-UID task remains a refusal.
#[test]
fn single_user_inventory_keeps_denied_own_processes_fail_closed() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return; // UID zero can open the denied fixture table.
    }
    let temp = tempfile::tempdir().unwrap();
    let task = fixture_process(temp.path(), "1", uid, temp.path());
    fs::set_permissions(task.join("fd"), fs::Permissions::from_mode(0o000)).unwrap();
    let error =
        scan_single_user_processes(temp.path(), Instant::now() + Duration::from_secs(3), uid)
            .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}

/// Exercise the service environment selection with both strict and unavailable-reader policies.
#[test]
fn single_user_inventory_service_setting_controls_fallback() {
    const PROC: &str = "PG_TEST_HYGIENE_PROC_FIXTURE";
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return; // UID zero can read the otherwise denied fixture.
    }
    if let Some(proc) = std::env::var_os(PROC) {
        let proc = PathBuf::from(proc);
        let rows =
            super::hygiene_cleanup_references_from(&proc, Instant::now() + Duration::from_secs(5));
        if std::env::var_os("PG_PROCESS_INVENTORY").is_some_and(|mode| mode == "own-user") {
            let rows = rows.unwrap();
            assert!(rows.reader_notice.unwrap().contains("own-user"));
        } else {
            assert_eq!(rows.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let task = fixture_process(temp.path(), "1", 0, temp.path());
    fs::set_permissions(task.join("fd"), fs::Permissions::from_mode(0o000)).unwrap();
    for mode in ["", "own-user"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "disk_runtime::hygiene::uid_tests::single_user_inventory_service_setting_controls_fallback"])
            .env(PROC, temp.path())
            .env("PG_PROCESS_INVENTORY", mode)
            .env("PG_PROCESS_CWD_READER", temp.path().join("missing-reader"))
            .output().unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
            "{output:?}"
        );
    }
}

/// Kernel threads remain visible in proc even though path reads cannot supply references.
#[test]
fn scoped_inventory_ignores_kernel_threads_without_ignoring_userspace() {
    let root = tempfile::tempdir().unwrap();
    let pid = fixture_process(root.path(), "1", 0, root.path());
    let stat = |flags: u32| {
        fs::write(
            pid.join("stat"),
            format!("1 (kernel) I 0 0 0 0 0 {flags} {} 42\n", "0 ".repeat(12)),
        )
        .unwrap();
    };
    fs::remove_file(pid.join("environ")).unwrap();
    stat(0x0020_0000);
    assert!(
        super::scan_hygiene_processes(root.path(), Instant::now() + Duration::from_secs(1)).is_ok()
    );
    stat(0);
    assert!(
        super::scan_hygiene_processes(root.path(), Instant::now() + Duration::from_secs(1))
            .is_err()
    );
}
