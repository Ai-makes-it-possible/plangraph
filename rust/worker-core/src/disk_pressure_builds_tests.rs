use super::*;
use std::{cell::Cell, process::Command};

/// Keep an undelivered stop in the journal and cancel it when the hold clears.
#[test]
fn pending_disk_sleep_stop_is_retained_and_cancelled_on_release() {
    let current = || {
        Ok(Some((
            (),
            ProcStat {
                state: b'D',
                parent: 1,
                started: 2,
            },
        )))
    };
    let continued = Cell::new(0);
    let resume = |_: &()| {
        continued.set(continued.get() + 1);
        Ok(())
    };
    let kept = keep_paused(current(), true, resume).unwrap();
    assert_eq!(continued.get(), 0);
    let released = keep_paused(current(), false, resume).unwrap();
    assert_eq!((kept, released, continued.get()), (true, false, 1));
}

/// A sampler launched by Cargo must exclude its entire ancestor build from pause selection.
#[test]
fn sampler_never_selects_its_cargo_ancestor_tree() {
    const ROOT: &str = "PG_PRESSURE_TEST_ROOT";
    const SAMPLER: &str = "PG_PRESSURE_TEST_SAMPLER";
    const TEST: &str = concat!(
        "disk_pressure::builds::tests::",
        "sampler_never_selects_its_cargo_ancestor_tree"
    );

    if let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) {
        if let Some(sampler) = std::env::var_os(SAMPLER) {
            let output = crate::host_command::capture(
                Command::new(sampler)
                    .args(["--exact", TEST, "--nocapture"])
                    .env_remove(SAMPLER),
                Duration::from_secs(10),
            )
            .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        } else {
            let device = root.metadata().unwrap().dev();
            // SAFETY: geteuid takes no arguments.
            let uid = unsafe { libc::geteuid() };
            let sampled = youngest_builds(
                &BTreeSet::from([device]),
                &[root],
                &BTreeSet::new(),
                uid,
                Instant::now() + Duration::from_secs(4),
            )
            .unwrap();
            assert!(
                sampled.is_empty(),
                "selected PIDs {:?}",
                sampled.iter().map(|task| task.pid).collect::<Vec<_>>()
            );
        }
        return;
    }

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let driver = std::env::current_exe().unwrap();
    let cargo = root.join("cargo");
    crate::executable_test_support::write_executable(&cargo, fs::read(&driver).unwrap());
    let output = crate::host_command::capture(
        Command::new(&cargo)
            .args(["--exact", TEST, "--nocapture"])
            .env(ROOT, &root)
            .env(SAMPLER, &driver)
            .env("CARGO_TARGET_DIR", &root),
        Duration::from_secs(15),
    )
    .unwrap();
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed") && output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
