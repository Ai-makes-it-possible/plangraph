//! Exercise pressure removal with a real non-dumpable process and a controlled parent.
use super::*;
use pg_worker_core::{
    disk_hygiene::{Budget, HygieneReport, ReclaimChecks},
    disk_hygiene_drive::{configured, Targets},
    disk_runtime::hygiene_cleanup_references_from,
};
use std::{os::unix::fs::symlink, os::unix::process::CommandExt, time::Instant};

/// A non-dumpable child keeps named build output or blocks the pass without usable scope.
#[test]
#[serial_test::serial(live_hygiene_inventory)]
fn non_dumpable_build_scopes_pressure_cleanup_to_its_clone() {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return;
    }
    if !support::isolated_test(|_| {}) {
        return;
    }
    let Some((mount, fixture)) = support::mounted_hygiene_fixture() else {
        return;
    };
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    drive_profile(
        &home,
        &home.join("repo"),
        &format!(
            "[[drives]]\npath = {:?}\nroles = [\"cache\"]\norder = 1\ncleanup_free_gb = 1",
            mount.to_str().unwrap()
        ),
    );
    let drives = configured().unwrap();
    assert_eq!(drives.len(), 1);
    for case in ["ancestor", "argument", "unscoped"] {
        let root = fixture.path().join(case);
        let proc = root.join("proc");
        let clone_a = root.join("clone-a");
        let clone_b = root.join("clone-b");
        let [a, b] = [&clone_a, &clone_b].map(|clone| {
            let target = clone.join("cargo-target");
            fs::create_dir_all(&target).unwrap();
            fs::write(target.join("artifact"), [1; 4096]).unwrap();
            target
        });
        let parent_id = std::process::id();
        let parent = proc.join(parent_id.to_string());
        fs::create_dir_all(parent.join("fd")).unwrap();
        let parent_name = if case == "ancestor" {
            "writer"
        } else {
            "systemd"
        };
        fs::write(parent.join("comm"), parent_name).unwrap();
        fs::write(
            parent.join("status"),
            format!("Uid: {uid} {uid} {uid} {uid}\n"),
        )
        .unwrap();
        fs::write(
            parent.join("stat"),
            format!("{parent_id} ({parent_name}) S 1 {} 42\n", "0 ".repeat(17)),
        )
        .unwrap();
        fs::write(parent.join("maps"), b"").unwrap();
        if case == "ancestor" {
            fs::write(parent.join("environ"), b"").unwrap();
        }
        for name in ["exe", "root"] {
            symlink(&root, parent.join(name)).unwrap();
        }
        // Only an ancestor below the user manager may supply a cwd.
        symlink(
            if case == "argument" { &root } else { &a },
            parent.join("cwd"),
        )
        .unwrap();
        let mut child = Command::new(CARGO_FIXTURE);
        let argument = if case == "argument" {
            a.join("artifact")
        } else {
            PathBuf::from("artifact")
        };
        child
            .arg0("fixture-cargo")
            .arg("unreadable-cargo")
            .arg(argument)
            .current_dir(&a);
        support::with_unreadable_proc_command(child, |pid| {
            symlink(
                Path::new("/proc").join(pid.to_string()),
                proc.join(pid.to_string()),
            )
            .unwrap();
            let mut targets = Targets::for_drives(&drives).unwrap();
            targets.include_shared(&[a.clone(), b.clone()], &[], &[]);
            let mut report = HygieneReport::new(Duration::ZERO, false);
            targets.reclaim(
                &drives,
                &mut report,
                &root.join("state"),
                &Budget::new(Instant::now(), &Instant::now),
                &ReclaimChecks {
                    inventory: &|end| {
                        let inventory = hygiene_cleanup_references_from(&proc, end)?;
                        assert_eq!(inventory.unreadable_processes[&pid.to_string()], "cargo");
                        if case != "ancestor" {
                            assert_eq!(
                                inventory.unreadable_processes[&parent_id.to_string()],
                                "systemd"
                            );
                        }
                        Ok(inventory)
                    },
                    protection: &|_, _| Ok(None),
                    space: &|_| Ok(1),
                },
            );
            assert!(a.join("artifact").is_file(), "{case}: {report:?}");
            assert_eq!(b.exists(), case == "unscoped", "{case}: {report:?}");
            let reason = if case == "unscoped" {
                format!("pressure cleanup: process_inventory_unreadable: PID {pid} (cargo)")
            } else {
                "pressure cleanup: busy".into()
            };
            assert!(
                report
                    .summary
                    .skipped
                    .iter()
                    .any(|row| row.ends_with(&reason)),
                "{case}: {report:?}"
            );
        });
    }
}
