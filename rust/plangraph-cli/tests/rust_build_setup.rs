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

/// A shell loads the service's writer roots and uses a shared target outside its checkout.
#[cfg(target_os = "linux")]
#[test]
fn rust_build_env_exports_the_hand_writer_pool() {
    let home = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let config = home.path().join("config/plangraph");
    let root = home.path().join("writers");
    let checkout = root.join("writer/rust");
    let target = home.path().join("shared/cargo-target");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::create_dir_all(&checkout).unwrap();
    std::fs::write(
        config.join("hand-writer-reaper.env"),
        format!(
            "PLANGRAPH_HAND_WRITER_ROOTS={}\nPLANGRAPH_CARGO_TARGET_DIR={}\n",
            root.display(),
            target.display()
        ),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["rust-build", "env"])
        .current_dir(&checkout)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("PLANGRAPH_SPAWN_STATE", home.path().join("state"))
        .env("PLANGRAPH_DISK_MIN_FREE_PERCENT", "1")
        .env("CARGO_TARGET_DIR", checkout.join("target"))
        .env_remove("PLANGRAPH_ENV_FILE")
        .env_remove("PLANGRAPH_CARGO_TARGET_DIR")
        .env_remove("PLANGRAPH_HAND_WRITER_ROOTS")
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .output()
        .unwrap();
    let space = pg_worker_core::disk_runtime::disk_space(home.path()).unwrap();
    if space.meets_floor(pg_worker_core::work_disks::MIN_FREE_BYTES, 1) {
        assert!(output.status.success(), "{output:?}");
        let env = String::from_utf8(output.stdout).unwrap();
        assert!(
            env.lines()
                .any(|line| line == format!("CARGO_TARGET_DIR={}", target.display())),
            "{env}"
        );
        assert!(
            env.lines()
                .any(|line| line == format!("CARGO_BUILD_BUILD_DIR={}", target.display())),
            "{env}"
        );
    } else {
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("disk_low: shared Cargo drive"),
            "{output:?}"
        );
    }
}
