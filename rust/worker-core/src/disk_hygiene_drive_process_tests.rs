//! Exercise pressure deletion with controlled proc entries.
use super::*;
use std::{fs, io::Write, os::unix::fs::symlink, time::Duration};

/// Provide all process fields the scanner uses, with an independently supplied UID and cwd.
fn task(proc: &Path, pid: &str, uid: u32, cwd: &Path, name: &str) -> PathBuf {
    let path = proc.join(pid);
    fs::create_dir_all(path.join("fd")).unwrap();
    fs::write(
        path.join("status"),
        format!("Uid:\t{uid}\t{uid}\t{uid}\t{uid}\n"),
    )
    .unwrap();
    fs::write(
        path.join("stat"),
        format!("{pid} ({name}) S {} 42\n", "0 ".repeat(18)),
    )
    .unwrap();
    fs::write(path.join("comm"), name).unwrap();
    for field in ["maps", "environ"] {
        fs::write(path.join(field), b"").unwrap();
    }
    for field in ["cwd", "exe", "root"] {
        symlink(cwd, path.join(field)).unwrap();
    }
    path
}

/// Simulate loss of access to the final stat after all earlier fields were readable.
fn lose_final_stat(task: PathBuf) -> std::thread::JoinHandle<()> {
    let comm = task.join("comm");
    fs::remove_file(&comm).unwrap();
    let name = std::ffi::CString::new(comm.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: name is a terminated path inside the private fixture.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    std::thread::spawn(move || {
        let mut writer = OpenOptions::new().write(true).open(&comm).unwrap();
        fs::remove_file(&comm).unwrap();
        fs::write(comm, "service").unwrap();
        fs::remove_file(task.join("stat")).unwrap();
        fs::create_dir(task.join("stat")).unwrap();
        writer.write_all(b"service").unwrap();
    })
}

/// Only a verified foreign gap or a vanished PID permits an idle target to be removed.
#[test]
fn pressure_uses_owner_evidence_from_injected_proc_table() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let foreign_uid = if uid == 0 { 1 } else { 0 };
    for scenario in ["foreign", "own", "unknown", "foreign-busy"] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let proc = root.join("proc");
        let target = root.join("cargo-target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("artifact"), [0x5a; 4096]).unwrap();
        fs::create_dir_all(proc.join("3")).unwrap(); // Listed PID has already lost its stat.
        let foreign = task(&proc, "1", foreign_uid, &root, "service");
        fs::remove_file(foreign.join("environ")).unwrap();
        let late = lose_final_stat(task(&proc, "2", foreign_uid, &root, "service"));
        match scenario {
            "own" => {
                let own = task(&proc, "4", uid, &root, "own-worker");
                fs::remove_file(own.join("environ")).unwrap();
            }
            "unknown" => {
                let unknown = task(&proc, "4", uid, &root, "worker");
                fs::remove_file(unknown.join("environ")).unwrap();
                fs::remove_file(unknown.join("status")).unwrap();
            }
            "foreign-busy" => {
                task(&proc, "4", foreign_uid, &target, "worker");
            }
            _ => (),
        }
        let drive = DriveLimits {
            mount: root.clone(),
            backing: None,
            alarm: None,
            cleanup: Some(10),
        };
        let mut report = HygieneReport::new(Duration::ZERO, false);
        let mut handled = BTreeSet::new();
        reclaim_drive(
            &drive,
            [(target.as_path(), false)].into_iter(),
            &mut report,
            &root.join("state"),
            Instant::now() + Duration::from_secs(10),
            &|end| disk_runtime::hygiene_cleanup_references_from(&proc, end),
            &|_, _| Ok(None),
            &|_| {
                Ok(VolumeReading {
                    device: root.metadata()?.dev(),
                    free: 1,
                    observed_at: 1,
                })
            },
            &|| true,
            &mut handled,
        )
        .unwrap();
        late.join().unwrap();
        assert_eq!(
            target.exists(),
            scenario != "foreign",
            "{scenario}: {report:?}"
        );
        assert!(handled.contains(&target), "{scenario}: {report:?}");
        let expected = match scenario {
            "own" => Some("process_inventory_unreadable: PID 4 (own-worker)"),
            "unknown" => Some("process_inventory_unreadable: PID 4 (worker)"),
            "foreign-busy" => Some("pressure cleanup: busy"),
            _ => None,
        };
        if let Some(expected) = expected {
            assert!(
                report
                    .summary
                    .skipped
                    .iter()
                    .any(|row| row.ends_with(expected)),
                "{scenario}: {report:?}"
            );
        }
    }
}
