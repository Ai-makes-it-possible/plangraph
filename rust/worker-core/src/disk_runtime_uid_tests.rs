//! Unprivileged process evidence exercises the normal per-tree removal boundary.
use super::{hygiene_cleanup_references_from, scan_hygiene_processes};
use crate::disk_hygiene::{
    reclaim_with_final_protection, Budget, Candidate, Device, HygieneReport, ReclaimChecks,
    Thresholds,
};
use std::{
    fs,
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
    let inventory = |deadline| scan_hygiene_processes(&proc, deadline);
    let protection = |_: &Candidate, _: Instant| Ok(None);
    let checks = ReclaimChecks {
        inventory: &inventory,
        protection: &protection,
        space: &|_| Ok(1),
    };
    let rows = inventory(start + Duration::from_secs(3)).unwrap();
    assert!(rows.unreadable_processes.contains_key("2") || uid == 0);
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

/// Missing evidence from a live own-UID task appears in the observable receipt.
#[test]
fn observable_inventory_counts_denied_own_processes() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return; // UID zero can open the denied fixture table.
    }
    let temp = tempfile::tempdir().unwrap();
    let task = fixture_process(temp.path(), "1", uid, temp.path());
    fs::set_permissions(task.join("fd"), fs::Permissions::from_mode(0o000)).unwrap();
    let rows =
        scan_hygiene_processes(temp.path(), Instant::now() + Duration::from_secs(3)).unwrap();
    assert_eq!(
        rows.unreadable_processes.get("1").map(String::as_str),
        Some("fixture")
    );
}

/// Pressure requires complete evidence from its own user and keeps readable foreign references.
#[test]
fn review_pressure_accepts_verified_foreign_unreadable_processes() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let temp = tempfile::tempdir().unwrap();
    let busy = temp.path().join("busy");
    let idle = temp.path().join("idle");
    let proc = temp.path().join("proc");
    fixture_process(&proc, "1", if uid == 0 { 1 } else { 0 }, &busy);
    let inventory =
        || scan_hygiene_processes(&proc, Instant::now() + Duration::from_secs(3)).unwrap();
    let rows = inventory();
    assert!(rows.unreadable_processes.contains_key("1"));
    assert_eq!(rows.pressure_block(&idle), None);
    assert_eq!(rows.pressure_block(&busy), Some("busy"));
    let own = fixture_process(&proc, "2", uid, temp.path());
    assert_eq!(
        inventory().pressure_block(&idle),
        Some("process_inventory_unreadable")
    );
    fs::write(own.join("comm"), "ssh-agent").unwrap();
    assert_eq!(
        inventory().pressure_block(&idle),
        Some("process_inventory_unreadable")
    );
}

/// Exercise the service environment selection without an installed reader.
#[test]
fn observable_inventory_is_the_service_default() {
    const PROC: &str = "PG_TEST_HYGIENE_PROC_FIXTURE";
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return; // UID zero can read the otherwise denied fixture.
    }
    if let Some(proc) = std::env::var_os(PROC) {
        let proc = PathBuf::from(proc);
        let rows = hygiene_cleanup_references_from(&proc, Instant::now() + Duration::from_secs(5))
            .unwrap();
        assert_eq!(
            rows.unreadable_processes.get("1").map(String::as_str),
            Some("fixture")
        );
        assert!(rows.foreign_unreadable_processes.contains("1"));
        assert_eq!(rows.pressure_block(&proc.join("idle-target")), None);
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let task = fixture_process(temp.path(), "1", 0, temp.path());
    fs::set_permissions(task.join("fd"), fs::Permissions::from_mode(0o000)).unwrap();
    for mode in ["", "own-user"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "disk_runtime::hygiene::uid_tests::observable_inventory_is_the_service_default",
            ])
            .env(PROC, temp.path())
            .env("PG_PROCESS_INVENTORY", mode)
            .env("PG_PROCESS_CWD_READER", temp.path().join("missing-reader"))
            .output()
            .unwrap();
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
    let scan =
        || scan_hygiene_processes(root.path(), Instant::now() + Duration::from_secs(1)).unwrap();
    stat(0x0020_0000);
    assert!(scan().unreadable_processes.is_empty());
    stat(0);
    assert_eq!(scan().unreadable_processes["1"], "kernel");
}

/// Only missing fields from a still-live process of the cleanup user block either cleanup mode.
#[test]
fn hand_writer_inventory_requires_only_live_own_process_fields() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let temp = tempfile::tempdir().unwrap();
    let proc = temp.path().join("proc");
    let elsewhere = temp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let live = fixture_process(&proc, "1", uid, &elsewhere);
    for name in ["root", "exe"] {
        symlink(&elsewhere, live.join(name)).unwrap();
    }
    fs::write(live.join("maps"), "").unwrap();
    fs::write(live.join("comm"), "live fixture").unwrap();
    let foreign = fixture_process(&proc, "2", uid + 1, &elsewhere);
    let exited = fixture_process(&proc, "3", uid, &elsewhere);
    let comm = exited.join("comm");
    let name = std::ffi::CString::new(comm.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: name is a terminated path in the test's private proc fixture.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let exit_during_read = std::thread::spawn(move || {
        use std::io::Write as _;
        let mut comm = fs::OpenOptions::new().write(true).open(comm).unwrap();
        fs::write(exited.join("stat"), "3 (fixture) Z").unwrap();
        comm.write_all(b"exiting fixture").unwrap();
    });
    let inventory =
        || scan_hygiene_processes(&proc, Instant::now() + Duration::from_secs(2)).unwrap();
    let candidate = temp.path().join("output");
    let rows = inventory();
    exit_during_read.join().unwrap();
    assert!(rows.unreadable_processes.contains_key("2"));
    assert!(!rows.unreadable_processes.contains_key("3"));
    assert_eq!(rows.pressure_block(&candidate), None);
    assert_eq!(
        rows.hand_writer_blocking_reason(&candidate, Path::new(""), &[]),
        None
    );
    fs::remove_file(live.join("exe")).unwrap();
    let rows = inventory();
    assert!(rows.unreadable_processes.contains_key("1"));
    assert_eq!(
        rows.pressure_block(&candidate),
        Some("process_inventory_unreadable")
    );
    assert_eq!(
        rows.hand_writer_blocking_reason(&candidate, Path::new(""), &[]),
        Some("process_inventory_unreadable")
    );
    fs::remove_dir_all(foreign).unwrap();
}

/// Both cleanup modes exempt only verified session helpers and still report their names.
#[test]
fn unreadable_session_helpers_require_the_expected_parent_chain() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let temp = tempfile::tempdir().unwrap();
    let proc = temp.path().join("proc");
    let clone = temp.path().join("clone");
    fs::create_dir(&clone).unwrap();
    let task = |id: &str, name: &str, parent: u32, owner| {
        let path = fixture_process(&proc, id, owner, &clone);
        fs::write(path.join("comm"), name).unwrap();
        fs::write(
            path.join("stat"),
            format!("{id} ({name}) S {parent} {} 42\n", "0 ".repeat(17)),
        )
        .unwrap();
        path
    };
    for (id, name, parent, owner) in [
        ("1", "init", 0, uid + 1),
        ("2", "sshd", 1, uid + 1),
        ("9", "shell", 10, uid),
        ("12", "systemd", 9, uid),
    ] {
        let path = task(id, name, parent, owner);
        fs::remove_file(path.join("cwd")).unwrap();
        for field in ["cwd", "root", "exe"] {
            symlink(temp.path(), path.join(field)).unwrap();
        }
        fs::write(path.join("maps"), "").unwrap();
    }
    let helpers = [
        ("10", "systemd", 1),
        ("3", "(sd-pam)", 10),
        ("4", "sshd", 2),
        ("5", "ssh-agent", 10),
        ("6", "sshd-session", 4),
        ("7", "gpg-agent", 10),
        ("8", "fusermount3", 9),
    ];
    for (id, name, parent) in helpers {
        task(id, name, parent, uid);
    }
    let check = || scan_hygiene_processes(&proc, Instant::now() + Duration::from_secs(2)).unwrap();
    let inventory = check();
    assert_eq!(inventory.pressure_block(&clone), None);
    assert_eq!(
        inventory.hand_writer_blocking_reason(&clone, Path::new(""), &[]),
        None
    );
    for (id, name, _) in helpers {
        assert_eq!(inventory.unreadable_processes[id], name);
        assert!(!inventory.foreign_unreadable_processes.contains(id));
    }
    for (name, parent) in [
        ("systemd", 9),
        ("(sd-pam)", 2),
        ("ssh-agent", 9),
        ("gpg-agent", 9),
        ("gpg-agent", 12),
        ("sshd", 9),
        ("sshd-session", 9),
        ("fusermount3", 99),
        ("cargo", 99),
    ] {
        let path = task("11", name, parent, uid);
        fs::write(
            path.join("cmdline"),
            [
                b"worker\0".as_slice(),
                clone.as_os_str().as_encoded_bytes(),
                b"\0",
            ]
            .concat(),
        )
        .unwrap();
        let inventory = check();
        let reason = if parent == 99 {
            "process_inventory_unreadable"
        } else {
            "busy"
        };
        assert_eq!(inventory.pressure_block(&clone), Some(reason), "{name}");
        let idle = temp.path().join("idle");
        let scope = if parent == 99 { &idle } else { &clone };
        assert_eq!(
            inventory.hand_writer_blocking_reason(scope, Path::new(""), &[]),
            Some(reason),
            "{name}"
        );
        if parent == 99 {
            assert!(inventory
                .pressure_inventory_error()
                .to_string()
                .contains(&format!("PID 11 ({name})")));
        }
        fs::remove_dir_all(path).unwrap();
    }
}
