//! Exercise pressure removal with a real non-dumpable process.
use super::*;
use pg_worker_core::{
    disk_hygiene::{Budget, HygieneReport, ReclaimChecks},
    disk_hygiene_drive::{configured, Targets},
    disk_runtime::hygiene_cleanup_references_from,
};
use std::{os::unix::process::CommandExt, time::Instant};

/// A nondumpable Cargo process only keeps idle output that it visibly references.
#[test]
#[serial_test::serial(live_hygiene_inventory)]
fn non_dumpable_build_only_keeps_visibly_referenced_pressure_output() {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 || !support::isolated_test(|_| {}) {
        return;
    }
    let Some((mount, fixture)) = support::mounted_hygiene_fixture() else {
        return;
    };
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let (_repo_fixture, repo, _) = super::fixture();
    drive_profile(
        &home,
        &home.join("repo"),
        &format!(
            "[[drives]]\npath = {mount:?}\nroles = [\"cache\"]\norder = 1\ncleanup_free_gb = 1"
        ),
    );
    let drives = configured().unwrap();
    assert_eq!(drives.len(), 1);
    for references_target in [true, false] {
        let root = tempfile::tempdir_in(fixture.path()).unwrap();
        let clone = root.path().join("clone");
        let target = support::idle_writer_target(&repo, &clone);
        support::git(
            &clone,
            &[
                "remote",
                "set-url",
                "origin",
                "https://example.invalid/fixture/repo.git",
            ],
        );
        let proc = root.path().join("proc");
        fs::create_dir(&proc).unwrap();
        let argument = if references_target {
            target.join("debug")
        } else {
            PathBuf::from("debug")
        };
        let mut child = Command::new(CARGO_FIXTURE);
        child
            .arg0("fixture-cargo")
            .arg("unreadable-cargo")
            .arg(argument)
            .current_dir(&target);
        support::with_unreadable_proc_command(child, |pid| {
            std::os::unix::fs::symlink(
                Path::new("/proc").join(pid.to_string()),
                proc.join(pid.to_string()),
            )
            .unwrap();
            let mut targets = Targets::for_drives(&drives).unwrap();
            targets.include_shared(std::slice::from_ref(&target), &[], &[]);
            let mut report = HygieneReport::new(Duration::ZERO, false);
            targets.reclaim(
                &drives,
                &mut report,
                &root.path().join("state"),
                &Budget::new(Instant::now(), &Instant::now),
                &ReclaimChecks {
                    inventory: &|end| {
                        hygiene_cleanup_references_from(&proc, end).inspect(|rows| {
                            assert_eq!(rows.unreadable_processes[&pid.to_string()], "cargo");
                        })
                    },
                    protection: &|_, _| Ok(None),
                    space: &|_| Ok(1),
                },
            );
            assert_eq!(target.exists(), references_target, "{report:?}");
        });
    }
}
