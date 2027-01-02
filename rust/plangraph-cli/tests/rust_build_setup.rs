//! `plangraph setup` puts the Rust build settings on a host; they equal the repository defaults.
use pg_worker_core::rust_build::{RustBuild, HOST_FILE};
use plangraph_cli::setup::{run_selected, Mode, MANIFEST};
use std::process::Command;

fn run(home: &std::path::Path, mode: Mode) -> i32 {
    run_selected(home, MANIFEST, mode, Some("rust-build")).0
}

#[test]
fn a_fresh_home_is_set_up_and_a_host_value_survives() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(run(home.path(), Mode::Check), 1, "a fresh home drifts");
    assert_eq!(run(home.path(), Mode::Apply), 0);
    assert_eq!(run(home.path(), Mode::Check), 0);
    let file = home.path().join(HOST_FILE);
    let text = std::fs::read_to_string(&file).unwrap();
    let settings = RustBuild::resolve(Some(&text), &|_| None);
    assert_eq!(
        settings,
        RustBuild::defaults(),
        "the manifest writes the defaults"
    );
    std::fs::write(&file, "PLANGRAPH_RUST_BUILD_MIN_JOBS=8\n").unwrap();
    assert_eq!(run(home.path(), Mode::Apply), 0);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("MIN_JOBS=8"),
        "a key the host set is kept: {text}"
    );
    assert_eq!(RustBuild::resolve(Some(&text), &|_| None).min_jobs, 8);
}

#[test]
fn rust_build_env_reads_the_user_profile_when_home_is_unset() {
    let profile = tempfile::tempdir().unwrap();
    assert_eq!(run(profile.path(), Mode::Apply), 0);
    std::fs::write(
        profile.path().join(HOST_FILE),
        "PLANGRAPH_RUST_BUILD_DEBUG_INFO=line-tables-only\n",
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["rust-build", "env"])
        .env_remove("HOME")
        .env_remove(pg_worker_core::rust_build::ENV_DEBUG_INFO)
        .env("USERPROFILE", profile.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let env = String::from_utf8(output.stdout).unwrap();
    assert!(
        env.lines()
            .any(|line| line == "CARGO_PROFILE_DEV_DEBUG=line-tables-only"),
        "{env}"
    );
}

/// A hand-writer shell cannot fall back to its own target when no build drive fits.
#[cfg(target_os = "linux")]
#[test]
fn rust_build_env_refuses_unavailable_hand_writer_drive() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("writers");
    let checkout = root.join("writer/rust");
    std::fs::create_dir_all(&checkout).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["rust-build", "env"])
        .current_dir(checkout)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("PLANGRAPH_SPAWN_STATE", home.path().join("state"))
        .env("PLANGRAPH_HAND_WRITER_ROOTS", root.canonicalize().unwrap())
        .env("PLANGRAPH_BUILD_MOUNTS", home.path().join("missing-drive"))
        .env_remove("PLANGRAPH_ENV_FILE")
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("disk_low"),
        "{output:?}"
    );
}

/// Losing the only writer-root source cannot turn a refused build into an ordinary build.
#[cfg(target_os = "linux")]
#[test]
fn rust_build_env_refuses_unreadable_hand_writer_settings() {
    use std::fs;

    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    let root = home.path().join("writers");
    let checkout = root.join("writer/rust");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&checkout).unwrap();
    let settings = config.join("hand-writer-reaper.env");
    let contents = format!("PLANGRAPH_HAND_WRITER_ROOTS={}\n", root.display());
    fs::write(&settings, &contents).unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    cli.args(["rust-build", "env"])
        .current_dir(checkout)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("PLANGRAPH_SPAWN_STATE", home.path().join("state"))
        .env("PLANGRAPH_BUILD_MOUNTS", home.path().join("missing-drive"))
        .env_remove("PLANGRAPH_HAND_WRITER_ROOTS")
        .env_remove("PLANGRAPH_ENV_FILE");

    let refused = cli.output().unwrap();
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stderr).contains("disk_low"));
    fs::write(settings, [contents.as_bytes(), b"\xff"].concat()).unwrap();

    let unreadable = cli.output().unwrap();
    assert_eq!(unreadable.status.code(), Some(2), "{unreadable:?}");
    assert!(unreadable.stdout.is_empty(), "{unreadable:?}");
    assert!(
        String::from_utf8_lossy(&unreadable.stderr).contains("hand-writer settings unavailable")
    );
}

/// A writer shell can export the shared target or the slot from its launcher.
#[cfg(target_os = "linux")]
#[test]
fn rust_build_env_exports_the_hand_writer_pool() {
    use pg_worker_core::disk_runtime::DiskSpace;
    const FIXTURE: &str = "PG_TEST_MANUAL_WRITER_HOME";
    if let Some(home) = std::env::var_os(FIXTURE) {
        let home = std::path::Path::new(&home);
        let target = home.join("shared/cargo-target");
        let settings = RustBuild::defaults();
        let effective = Default::default();
        let run = |free| {
            settings.env_for_directory(home, None, &effective, |path| {
                assert_eq!(path, target.parent().unwrap());
                Ok(DiskSpace {
                    free,
                    total: 100 << 30,
                })
            })
        };
        let env = run(80 << 30).unwrap();
        assert!(
            env.contains(&format!("CARGO_TARGET_DIR={}", target.display())),
            "{env:?}"
        );
        assert!(
            env.contains(&format!("CARGO_BUILD_BUILD_DIR={}", target.display())),
            "{env:?}"
        );
        let error = run(0).unwrap_err();
        assert!(
            error.to_string().contains("disk_low: shared Cargo drive"),
            "{error:?}"
        );
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    let root = home.path().join("writers");
    let checkout = root.join("writer/rust");
    let target = home.path().join("shared/cargo-target");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::create_dir_all(&checkout).unwrap();
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(
        config.join("hand-writer-reaper.env"),
        format!(
            "PLANGRAPH_HAND_WRITER_ROOTS={}\nPLANGRAPH_CARGO_TARGET_DIR={}\n",
            root.display(),
            target.display()
        ),
    )
    .unwrap();
    let state = home.path().join("state");
    let configure = |command: &mut Command| {
        command
            .current_dir(&checkout)
            .env(FIXTURE, home.path())
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path().join("config"))
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("PLANGRAPH_DISK_MIN_FREE_PERCENT", "1")
            .env("CARGO_TARGET_DIR", checkout.join("target"))
            .env_remove("PLANGRAPH_ENV_FILE")
            .env_remove("PLANGRAPH_CARGO_TARGET_DIR")
            .env_remove("PLANGRAPH_HAND_WRITER_ROOTS")
            .env_remove("PLANGRAPH_BUILD_DRIVE_POLICY")
            .env_remove(pg_worker_core::cargo_build_target::PIN_ENV)
            .env_remove(pg_worker_core::cargo_pool::WRITER_SLOT_ENV)
            .env_remove("PLANGRAPH_BUILD_MOUNTS");
    };
    let mut fixture = Command::new(std::env::current_exe().unwrap());
    fixture.args([
        "--exact",
        "rust_build_env_exports_the_hand_writer_pool",
        "--nocapture",
    ]);
    configure(&mut fixture);
    let output = fixture.output().unwrap();
    assert!(output.status.success(), "{output:?}");

    let slot =
        pg_worker_core::cargo_run_target::acquire_run_target(&target, "run-shell", 0).unwrap();
    let pin = pg_worker_core::cargo_build_target::Placement::legacy(target.clone());
    let mut cli = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    cli.args(["rust-build", "env"]);
    configure(&mut cli);
    cli.env("CARGO_TARGET_DIR", &slot.path)
        .env("CARGO_BUILD_BUILD_DIR", &slot.path)
        .env(
            pg_worker_core::cargo_build_target::PIN_ENV,
            serde_json::to_string(&pin).unwrap(),
        );
    let output = cli.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line == format!("CARGO_TARGET_DIR={}", target.display())));

    pg_worker_core::cargo_pool::configure_writer_slot(&mut cli, &slot.path);
    let output = cli.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let env = String::from_utf8(output.stdout).unwrap();
    for key in ["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"] {
        assert!(
            env.lines()
                .any(|line| line == format!("{key}={}", slot.path.display())),
            "{env}"
        );
    }
    drop(slot);
    let _replacement =
        pg_worker_core::cargo_run_target::acquire_run_target(&target, "run-shell", 0).unwrap();
    let output = cli.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line == format!("CARGO_TARGET_DIR={}", target.display())));

    // The CLI entry point must also recognize the writer root and propagate admission refusal.
    use pg_worker_core::disk_pressure::{record, Limits};
    record(&state, 1, [(7, 0)].into(), Limits::new(1, 2, 3).unwrap()).unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    cli.args(["rust-build", "env"]);
    configure(&mut cli);
    let output = cli.output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("disk_low: build hold"),
        "{output:?}"
    );
}
