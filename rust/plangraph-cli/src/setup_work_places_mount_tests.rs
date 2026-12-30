use super::fixture::{check_rows, refused, result, Fixture};
use pg_worker_core::executable_test_support::write_private_executable;
use std::{env, fs, os::unix::fs::symlink};

#[test]
fn native_setup_refuses_mounted_primary_relocation_with_real_pool() {
    let fixture = Fixture::new();
    let primary = fixture.build.join("plangraph/cargo-target");
    let pool = primary.with_file_name("cargo-target-pool");
    let relocated = fixture.build.join("relocated");
    for path in [&primary, &pool, &relocated] {
        fs::create_dir_all(path).unwrap();
    }
    fixture.site(&primary, &[]);
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    fs::write(
        fixture.settings.with_file_name("plangraph.env"),
        format!("PLANGRAPH_BUILD_MOUNTS={}\n", fixture.build.display()),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let mut command = fixture.cli(args);
        command.env("PG_TEST_BUILD_MOUNT", &fixture.build);
        command
    };
    assert_eq!(
        result(&mut run(&[
            "setup",
            "apply",
            "--component",
            "work-places",
            "--dry-run"
        ]))
        .0,
        0
    );
    fs::remove_dir(&primary).unwrap();
    symlink(&relocated, &primary).unwrap();
    refused(
        &mut run(&["setup", "apply"]),
        "pg-spawnd-serve invalid-mounted-cargo-primary",
    );
    assert!(!fixture.settings.exists());
    assert!(!fixture.settings.with_file_name("rust-build.env").exists());
    fs::remove_file(&primary).unwrap();
    fs::create_dir(&primary).unwrap();
    fs::remove_dir(&pool).unwrap();
    symlink(&relocated, &pool).unwrap();
    refused(
        &mut run(&["setup", "apply"]),
        "pg-spawnd-serve invalid-native-cargo-pool",
    );
    assert!(!fixture.settings.exists());
}

#[test]
fn setup_counts_literal_mount_spellings_in_pinned_policy() {
    let fixture = Fixture::new();
    let primary = fixture.build.join("plangraph/cargo-target");
    fs::create_dir_all(&primary).unwrap();
    fixture.site(&primary, &[]);
    let with_slash = format!("{}/", fixture.build.display());
    let mounts = env::join_paths([fixture.build.as_os_str(), with_slash.as_ref()]).unwrap();
    let apply = |mounts: &std::ffi::OsStr, policy: &str| {
        let mut command = fixture.cli(&["setup", "apply"]);
        command
            .env("PG_TEST_BUILD_MOUNT", &fixture.build)
            .env("PLANGRAPH_BUILD_MOUNTS", mounts)
            .env("PLANGRAPH_BUILD_DRIVE_POLICY", policy);
        result(&mut command)
    };
    let (code, rows) = apply(&mounts, "pinned:5");
    assert_eq!(code, 1, "{rows}");
    check_rows(&rows, "hosts build-placement-unavailable");
    assert!(!fixture.settings.exists());
    let (code, rows) = apply(&mounts, "pinned:5:5");
    assert_eq!(code, 2, "{rows}");
    check_rows(&rows, "setup host refused missing or invalid registry");
    let duplicates = env::join_paths([&fixture.build, &fixture.build]).unwrap();
    assert_eq!(apply(&duplicates, "pinned:5"), (code, rows));
    let reversed = env::join_paths([with_slash.as_ref(), fixture.build.as_os_str()]).unwrap();
    let (code, rows) = apply(&reversed, "pinned:5:5");
    assert_eq!(code, 1, "{rows}");
    check_rows(
        &rows,
        "PLANGRAPH_CARGO_TARGET_DIR build-placement-unavailable",
    );
    assert!(!fixture.settings.exists());
}

#[test]
fn general_setup_accepts_an_independent_pinned_release_target() {
    let fixture = Fixture::new();
    let mount = fixture.home.path().join("release-disk");
    let release = mount.join("plangraph/cargo-target");
    fs::create_dir_all(&release).unwrap();
    fixture.registry(serde_json::json!({}));
    // Give the fixture checkout the source clone's Git boundary, separate from the work disks.
    let checkout = tempfile::tempdir_in(env::current_dir().unwrap()).unwrap();
    let shared = fixture.home.path().join("shared");
    fs::create_dir(&shared).unwrap();
    fs::write(
        fixture.settings.with_file_name("host-sync.json"),
        serde_json::json!({
            "repo": checkout.path(), "shared_state": shared, "github_repo": "example/fixture",
            "host": "fixture-host", "canary": "fixture-host",
            "whoami": ["keeper", "whoami"], "spawn": ["spawn", "--dry-run"],
        })
        .to_string(),
    )
    .unwrap();
    write_private_executable(
        fixture.home.path().join("dpkg-query"),
        b"#!/bin/sh\nexit 1\n",
    );
    let service = fixture.settings.with_file_name("host-sync.env");
    let set_target = |target: &std::path::Path| {
        fs::write(
            &service,
            format!(
                "PLANGRAPH_BUILD_MOUNTS={}\nPLANGRAPH_BUILD_DRIVE_POLICY=pinned:5\nCARGO_TARGET_DIR={}\n",
                mount.display(),
                target.display()
            ),
        )
        .unwrap();
    };
    let general_preview = || {
        let mut command = fixture.cli(&["setup", "apply", "--dry-run"]);
        command.env("PG_TEST_BUILD_MOUNT", &mount);
        command
    };
    set_target(&release);
    let (code, rows) = result(&mut general_preview());
    assert_eq!(code, 0, "{rows}");
    check_rows(&rows, "rust-build");
    check_rows(&rows, "PLANGRAPH_CARGO_TARGET_DIR would-add");
    assert!(!fixture.settings.exists());
    set_target(&fixture.build);
    refused(&mut general_preview(), "release-cargo-target-differs");
    assert!(!fixture.settings.exists());
    set_target(&release);
    fixture.site(&fixture.build, &[&mount]);
    refused(&mut general_preview(), "plangraph-host-sync must-not-grow");
    assert!(!fixture.settings.exists());
    fixture.site(&fixture.build, &[]);

    // Exercise General Apply preflight and stop before fleet repairs can run.
    fs::remove_file(fixture.settings.with_file_name("hosts.json")).unwrap();
    let (code, rows) = result(
        fixture
            .cli(&["setup", "apply"])
            .env("PG_TEST_BUILD_MOUNT", &mount),
    );
    assert_eq!(code, 2, "{rows}");
    check_rows(&rows, "setup host refused missing or invalid registry");
    assert!(!fixture.settings.exists());
    let (code, rows) = result(
        fixture
            .component("apply")
            .env("PG_TEST_BUILD_MOUNT", &mount),
    );
    assert_eq!(code, 0, "{rows}");
    let installed =
        plangraph_cli::env::parse(&fs::read_to_string(&fixture.settings).unwrap()).unwrap();
    assert_eq!(
        installed["PLANGRAPH_CARGO_TARGET_DIR"],
        fixture.build.to_str().unwrap()
    );
}
