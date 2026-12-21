use super::*;
use std::{cell::Cell, process::Command};

/// A journaled task that is still running must receive another stop during a hold.
#[test]
fn reasserts_an_undelivered_or_cancelled_stop() {
    let sent = Cell::new(0);
    let kept = keep_paused(
        Ok(Some((
            (),
            ProcStat {
                state: b'S',
                parent: 1,
                started: 2,
            },
        ))),
        true,
        |_, signal| {
            sent.set(signal);
            Ok(true)
        },
    )
    .unwrap();
    assert!(kept);
    assert_eq!(sent.get(), libc::SIGSTOP);
}

/// Keep an undelivered stop in the journal and cancel it when the hold clears.
#[test]
fn modeled_disk_sleep_stop_is_retried_and_cancelled_on_release() {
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
    let sent = Cell::new(0);
    let signal = |_: &(), kind| {
        sent.set(kind);
        Ok(true)
    };
    assert!(keep_paused(current(), true, signal).unwrap());
    assert_eq!(sent.get(), libc::SIGSTOP);
    assert!(!keep_paused(current(), false, signal).unwrap());
    assert_eq!(sent.get(), libc::SIGCONT);
}

#[test]
fn cargo_target_environment_takes_precedence_in_either_order() {
    let fixture = tempfile::tempdir().unwrap();
    let proc = fixture.path().join("process");
    fs::create_dir(&proc).unwrap();
    std::os::unix::fs::symlink("/", proc.join("root")).unwrap();
    fs::write(proc.join("cmdline"), b"cargo\0build\0").unwrap();
    let explicit = fixture.path().join("explicit");
    let direct = fixture.path().join("direct");
    let configured = fixture.path().join("configured");
    let direct_env = format!("CARGO_TARGET_DIR={}\0", direct.display());
    let config_env = format!("CARGO_BUILD_TARGET_DIR={}\0", configured.display());
    for env in [
        format!("{config_env}{direct_env}"),
        format!("{direct_env}{config_env}"),
    ] {
        fs::write(proc.join("environ"), env).unwrap();
        assert_eq!(cargo_path(&proc).unwrap(), direct);
    }
    fs::write(proc.join("environ"), config_env).unwrap();
    assert_eq!(cargo_path(&proc).unwrap(), configured);
    fs::write(
        proc.join("cmdline"),
        format!("cargo\0build\0--target-dir\0{}\0", explicit.display()),
    )
    .unwrap();
    assert_eq!(cargo_path(&proc).unwrap(), explicit);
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
                Duration::from_secs(85),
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
            let held = BTreeSet::from([device]);
            let ancestry = sampler_ancestry().unwrap();
            let sampler = std::process::id();
            let sample = |recorded: &[Task], excluded: &BTreeSet<u32>| {
                youngest_builds(
                    &held,
                    std::slice::from_ref(&root),
                    recorded,
                    excluded,
                    uid,
                    Instant::now() + Duration::from_secs(25),
                )
                .unwrap()
            };
            let baseline = sample(&[], &BTreeSet::new());
            let cargo = baseline[0];
            assert_ne!(cargo.pid, sampler);
            assert!(ancestry.contains(&cargo.pid));
            assert!(baseline.iter().any(|task| task.pid == sampler));
            let repaired = sample(&[cargo], &BTreeSet::new());
            assert!(repaired.iter().any(|task| task.pid == sampler));
            assert!(!repaired.iter().any(|task| task.pid == cargo.pid));
            let sampled = sample(&[cargo], &ancestry);
            assert!(
                sampled.is_empty(),
                "selected PIDs {:?}",
                sampled.iter().map(|task| task.pid).collect::<Vec<_>>()
            );
            assert!(sample(&[], &ancestry).is_empty());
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
            .env("CARGO_TARGET_DIR", &root)
            .env_remove("CARGO_BUILD_TARGET_DIR"),
        Duration::from_secs(95),
    )
    .unwrap();
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed") && output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
