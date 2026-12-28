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
    for field in ["maps", "environ", "cmdline"] {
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

/// Git-ignored idle Cargo output admits unreadable tasks and still honors their visible paths.
#[test]
fn pressure_uses_owner_evidence_from_injected_proc_table() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let foreign_uid = u32::from(uid == 0);
    for (scenario, checkout, kept) in [
        ("foreign", false, None),
        ("unknown", false, Some("process_inventory_unreadable")),
        ("idle", true, None),
        ("cwd", true, Some("busy")),
        ("helper-fd", true, Some("busy")),
        ("absolute-arg", true, Some("busy")),
        ("young", true, Some("changed too recently")),
    ] {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let proc = root.join("proc");
        let clone = root.join("clone");
        let target = clone.join("target");
        let artifact = target.join("artifact");
        fs::create_dir_all(&target).unwrap();
        fs::write(&artifact, [1; 4096]).unwrap();
        if checkout {
            for args in [
                &["init"][..],
                &[
                    "remote",
                    "add",
                    "origin",
                    "https://example.invalid/fixture/repo.git",
                ],
            ] {
                assert!(crate::git_test_support::command(&clone)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success());
            }
            fs::write(clone.join(".gitignore"), "target/").unwrap();
            let tag = target.join("CACHEDIR.TAG");
            fs::write(&tag, crate::shared_target::CACHEDIR_SIGNATURE).unwrap();
            let age = if scenario == "young" { 1 } else { 3 };
            let changed = SystemTime::now() - Duration::from_secs(age * 3600);
            for path in [&target, &tag, &artifact] {
                fs::File::open(path).unwrap().set_modified(changed).unwrap();
            }
        }
        let foreign = task(&proc, "1", foreign_uid, &root, "service");
        fs::remove_file(foreign.join("environ")).unwrap();
        let late = (scenario == "foreign")
            .then(|| lose_final_stat(task(&proc, "2", foreign_uid, &root, "service")));
        fs::create_dir_all(proc.join("3")).unwrap(); // Listed PID has already lost its stat.
        if scenario != "foreign" {
            let cwd = if scenario == "cwd" { &target } else { &root };
            let name = if scenario == "helper-fd" {
                "ssh-agent"
            } else {
                "cargo"
            };
            let worker = task(&proc, "4", uid, cwd, name);
            fs::remove_file(worker.join("environ")).unwrap();
            match scenario {
                "unknown" => fs::remove_file(worker.join("status")).unwrap(),
                "helper-fd" => symlink(&artifact, worker.join("fd/5")).unwrap(),
                "absolute-arg" => {
                    fs::write(
                        worker.join("cmdline"),
                        artifact.as_os_str().as_encoded_bytes(),
                    )
                    .unwrap();
                    fs::remove_file(worker.join("root")).unwrap();
                }
                _ => (),
            }
        }
        let drive = DriveLimits {
            mount: root.clone(),
            backing: None,
            alarm: None,
            cleanup: Some(10),
        };
        let mut report = HygieneReport::new(Duration::ZERO, false);
        reclaim_drive(
            &drive,
            [(target.as_path(), false)].into_iter(),
            &mut report,
            &root.join("state"),
            Instant::now() + Duration::from_secs(10),
            &|end| {
                disk_runtime::hygiene_cleanup_references_from(&proc, end).inspect(|rows| {
                    if scenario != "foreign" {
                        assert!(rows.unreadable_processes.contains_key("4"));
                    }
                })
            },
            &|_, _| Ok(None),
            &|_| {
                Ok(VolumeReading {
                    device: root.metadata()?.dev(),
                    free: 1,
                    observed_at: 1,
                })
            },
            &|| true,
            &mut BTreeSet::new(),
        )
        .unwrap();
        if let Some(late) = late {
            late.join().unwrap();
        }
        assert_eq!(target.exists(), kept.is_some(), "{scenario}: {report:?}");
        if let Some(reason) = kept {
            assert!(
                report
                    .summary
                    .skipped
                    .iter()
                    .any(|row| row.ends_with(reason)),
                "{report:?}"
            );
        }
    }
}
