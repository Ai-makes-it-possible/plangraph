//! Unprivileged process evidence exercises the normal per-tree removal boundary.
use super::{hygiene_cleanup_references_from, scan_hygiene_processes};
use crate::disk_hygiene::{
    reclaim_with_final_protection, Budget, Candidate, Device, HygieneReport, ReclaimChecks,
    Thresholds,
};
use std::{
    fs,
    io::{BufRead as _, BufReader},
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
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
    fs::write(path.join("cmdline"), b"").unwrap();
    symlink(cwd, path.join("cwd")).unwrap();
    path
}

/// The path scan maps bind names even when the process shares the cleaner's mount namespace.
#[test]
fn scheduled_arguments_translate_a_bind_in_the_same_namespace() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let clone = base.join("writer");
    let target = clone.join("target");
    fs::create_dir_all(target.join("debug")).unwrap();
    let artifact = target.join("artifact");
    let relative = target.join("debug/artifact");
    fs::write(&artifact, b"keep").unwrap();
    fs::write(&relative, b"keep").unwrap();
    let bind = base.join("mounted-name");
    let outside = base.join("outside");
    fs::write(&outside, b"outside").unwrap();
    let mut child = LiveChild(
        Command::new("sh")
            .args([
                "-c",
                "printf 'ready\\n'; read line",
                "fixture",
                "target/debug/artifact",
            ])
            .args([bind.join("artifact"), bind.join("missing"), outside])
            .current_dir(&clone)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut ready = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready, "ready\n");
    let pid = Path::new("/proc").join(child.0.id().to_string());
    let dev = artifact.metadata().unwrap().dev();
    let mounts = vec![
        crate::proc_mounts::Mount {
            dev,
            root: "/".into(),
            point: "/".into(),
        },
        crate::proc_mounts::Mount {
            dev,
            root: target,
            point: bind,
        },
    ];
    let mut row = super::scan_pid(
        &pid,
        Instant::now() + Duration::from_secs(5),
        None,
        Some(&(mounts.clone(), mounts)),
    )
    .unwrap()
    .unwrap();
    row.finish_argument_scan(&[clone]).unwrap();
    assert_eq!(
        row.absolute_arguments,
        [artifact, relative]
            .map(|path| path.into_os_string().into_encoded_bytes())
            .into()
    );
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
    wait_for_directory_and_target(&pid, &paths[0], &paths[1]);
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

/// Hand-writer cleanup recognizes session helpers, while drive pressure still requires their evidence.
#[test]
fn unreadable_session_helpers_allow_hand_writer_cleanup() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let temp = tempfile::tempdir().unwrap();
    let proc = temp.path().join("proc");
    let task = |id: &str, name: &str, parent: u32, owner| {
        let path = fixture_process(&proc, id, owner, temp.path());
        fs::write(path.join("comm"), name).unwrap();
        fs::write(
            path.join("stat"),
            format!("{id} ({name}) S {parent} {} 42\n", "0 ".repeat(17)),
        )
        .unwrap();
        path
    };
    for (id, name, owner) in [("1", "systemd", uid), ("2", "sshd", 0)] {
        let path = task(id, name, 0, owner);
        for field in ["root", "exe"] {
            symlink(temp.path(), path.join(field)).unwrap();
        }
        fs::write(path.join("maps"), "").unwrap();
    }
    for (id, name, parent) in [
        ("3", "(sd-pam)", 1),
        ("4", "sshd", 2),
        ("5", "ssh-agent", 1),
        ("6", "sshd-session", 2),
    ] {
        task(id, name, parent, uid);
    }
    let check = || scan_hygiene_processes(&proc, Instant::now() + Duration::from_secs(2)).unwrap();
    let clone = temp.path().join("clone");
    let inventory = check();
    assert_eq!(
        inventory.hand_writer_blocking_reason(&clone, Path::new(""), &[]),
        None
    );
    assert_eq!(inventory.unreadable_processes["3"], "(sd-pam)");
    assert!(!inventory.foreign_unreadable_processes.contains("3"));
    assert_eq!(
        inventory.pressure_block(&clone),
        Some("process_inventory_unreadable")
    );
    for (name, parent) in [
        ("cargo", 1),
        ("unrecognized", 1),
        ("(sd-pam)", 2),
        ("sshd", 1),
    ] {
        let path = task("7", name, parent, uid);
        let inventory = check();
        assert_eq!(
            inventory.hand_writer_blocking_reason(&clone, Path::new(""), &[]),
            Some("process_inventory_unreadable"),
        );
        assert!(inventory
            .hand_writer_inventory_error()
            .to_string()
            .contains(&format!("PID 7 ({name})")));
        fs::remove_dir_all(path).unwrap();
    }
}

/// Wait, for at most 30 seconds, until `ready` holds: right after the spawn the kernel still
/// reports the test process's own command line, working directory and environment until the
/// child has run `exec`.
fn wait_for_child(pid: &str, what: &str, ready: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < limit, "child {pid} never showed {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Wait until the child shows its own command line, with `path` in it.
fn wait_for_command_line(pid: &str, path: &Path) {
    let needle = path.to_string_lossy().into_owned();
    wait_for_child(pid, "its command line", || {
        let line = fs::read(Path::new("/proc").join(pid).join("cmdline")).unwrap_or_default();
        String::from_utf8_lossy(&line).contains(&needle)
    });
}

/// Wait until the child stands in `cwd` and holds `CARGO_TARGET_DIR=target` in its environment.
fn wait_for_directory_and_target(pid: &str, cwd: &Path, target: &Path) {
    let needle = format!("CARGO_TARGET_DIR={}", target.display());
    wait_for_child(pid, "its directory and environment", || {
        let proc = Path::new("/proc").join(pid);
        let environment = fs::read(proc.join("environ")).unwrap_or_default();
        fs::read_link(proc.join("cwd")).is_ok_and(|now| now == cwd)
            && String::from_utf8_lossy(&environment)
                .split('\0')
                .any(|entry| entry == needle)
    });
}

/// A process that only names a clone on its command line still holds it, bare or after `=`.
#[test]
fn a_command_line_path_is_a_process_reference() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let proc = root.join("proc");
    fs::create_dir(&proc).unwrap();
    let (bare, named) = (root.join("bare"), root.join("named"));
    let child = LiveChild(
        Command::new("sh")
            .args(["-c", "sleep 60; :", "fixture"])
            .arg(&bare)
            .arg(format!("--out={}", named.display()))
            .arg("--parent=/x/../y")
            .spawn()
            .unwrap(),
    );
    let pid = child.0.id().to_string();
    wait_for_command_line(&pid, &bare);
    symlink(Path::new("/proc").join(&pid), proc.join(&pid)).unwrap();
    let rows = scan_hygiene_processes(&proc, Instant::now() + Duration::from_secs(30)).unwrap();
    for path in [&bare, &named] {
        assert!(rows.blocks(path), "{rows:?}");
    }
    assert!(!rows.blocks(&root.join("other")), "{rows:?}");
    assert!(
        !rows.references().any(|path| path.starts_with("/x")),
        "{rows:?}"
    );
}
