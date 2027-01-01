use super::fixture::{check_rows, refused, result, Fixture};
use std::{env, fs, os::unix::fs::symlink, process::Command};

/// A configured release must name the same explicit target Cargo placement will use.
#[test]
fn checks_release_explicit_cargo_target() {
    let fixture = Fixture::new();
    fixture.native_mount(&fixture.mount);
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    let service = fixture.settings.with_file_name("host-sync.env");
    fs::write(&service, "").unwrap();
    refused(&mut fixture.preview(), "release-cargo-target-missing");
    fs::write(
        &service,
        format!("CARGO_TARGET_DIR={}\n", fixture.writers.display()),
    )
    .unwrap();
    refused(&mut fixture.preview(), "release-cargo-target-differs");
    fs::write(
        &service,
        format!("CARGO_TARGET_DIR={}\n", fixture.build.display()),
    )
    .unwrap();
    assert_eq!(result(&mut fixture.preview()).0, 0);
}

/// A generated pinned policy takes precedence over the legacy fallback order.
#[test]
fn configured_pinned_policy_forbids_fallback() {
    let fixture = Fixture::new();
    let missing = fixture.home.path().join("detached");
    let mounts = std::env::join_paths([&missing, &fixture.mount]).unwrap();
    let mut command = fixture.preview();
    command
        .env("PLANGRAPH_BUILD_MOUNTS", mounts)
        .env("PLANGRAPH_BUILD_MOUNT_SELECTION", "ordered")
        .env("PLANGRAPH_BUILD_DRIVE_POLICY", "pinned:0:0");
    refused(&mut command, "build-placement-unavailable");
}

#[test]
fn native_setup_refuses_mounted_primary_relocation_with_real_pool() {
    let fixture = Fixture::new();
    let primary = &fixture.build;
    let pool = primary.with_file_name("cargo-target-pool");
    let relocated = fixture.mount.join("relocated");
    for path in [primary, &pool, &relocated] {
        fs::create_dir_all(path).unwrap();
    }
    fixture.native_mount(&fixture.mount);
    let run = |args: &[&str]| fixture.cli(args);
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
    fs::remove_dir(primary).unwrap();
    symlink(&relocated, primary).unwrap();
    refused(
        &mut run(&["setup", "apply"]),
        "pg-spawnd-serve invalid-mounted-cargo-primary",
    );
    assert!(!fixture.settings.exists());
    assert!(!fixture.settings.with_file_name("rust-build.env").exists());
    fs::remove_file(primary).unwrap();
    fs::create_dir(primary).unwrap();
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
    fixture.native_mount(&fixture.mount);
    let with_slash = format!("{}/", fixture.mount.display());
    let mounts = env::join_paths([fixture.mount.as_os_str(), with_slash.as_ref()]).unwrap();
    let apply = |mounts: &std::ffi::OsStr, policy: &str| {
        let mut command = fixture.cli(&["setup", "apply"]);
        command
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
    let duplicates = env::join_paths([&fixture.mount, &fixture.mount]).unwrap();
    assert_eq!(apply(&duplicates, "pinned:5"), (code, rows));
    let reversed = env::join_paths([with_slash.as_ref(), fixture.mount.as_os_str()]).unwrap();
    let (code, rows) = apply(&reversed, "pinned:5:5");
    assert_eq!(code, 1, "{rows}");
    check_rows(
        &rows,
        "PLANGRAPH_CARGO_TARGET_DIR build-placement-unavailable",
    );
    assert!(!fixture.settings.exists());
}

#[test]
fn general_setup_uses_the_ordered_release_target() {
    let fixture = Fixture::new();
    let alternate = fixture.home.path().join("release-alternate");
    fs::create_dir(&alternate).unwrap();
    let mounts = env::join_paths([&fixture.mount, &alternate]).unwrap();
    fixture.native_mount(&fixture.mount);
    fixture.registry(serde_json::json!({}));
    let checkout = fixture.home.path().join("checkout");
    fs::create_dir(&checkout).unwrap();
    let shared = fixture.home.path().join("shared");
    fs::create_dir(&shared).unwrap();
    fs::write(
        fixture.settings.with_file_name("host-sync.json"),
        serde_json::json!({
            "repo": checkout, "shared_state": shared, "github_repo": "example/fixture",
            "host": "fixture-host", "canary": "fixture-host",
            "whoami": ["keeper", "whoami"], "spawn": ["spawn", "--dry-run"],
        })
        .to_string(),
    )
    .unwrap();
    let probe = fixture.record_package_probe();
    let service = fixture.settings.with_file_name("host-sync.env");
    let set_target = |target: &std::path::Path| {
        fs::write(
            &service,
            format!(
                "PLANGRAPH_BUILD_MOUNTS={}\nPLANGRAPH_BUILD_DRIVE_POLICY=ordered:5:5\nCARGO_TARGET_DIR={}\n",
                mounts.to_str().unwrap(),
                target.display()
            ),
        )
        .unwrap();
    };
    let apply = || fixture.cli(&["setup", "apply"]);
    set_target(&alternate.join("plangraph/cargo-target"));
    refused(&mut apply(), "release-cargo-target-differs");
    assert!(!fixture.settings.exists());
    assert!(!probe.exists());
    set_target(&fixture.build);
    // The unit test verifies both writable mounts with an injected inventory.
    let (code, rows) = result(
        fixture
            .cli(&["setup", "apply", "--dry-run"])
            .env("FIXTURE_PREVIEW", "1"),
    );
    assert_eq!(code, 0, "{rows}");
    check_rows(&rows, "PLANGRAPH_CARGO_TARGET_DIR would-add");
    assert!(!fixture.settings.exists());
    let (_, rows) = result(&mut apply());
    assert!(probe.is_file(), "{rows}");
    check_rows(&rows, "hand-writer-reaper.env installed");
    let installed =
        plangraph_cli::env::parse(&fs::read_to_string(&fixture.settings).unwrap()).unwrap();
    assert_eq!(
        installed["PLANGRAPH_CARGO_TARGET_DIR"],
        fixture.build.to_str().unwrap()
    );
}

#[test]
fn general_apply_refuses_legacy_only_native_build_before_repairs() {
    const NATIVE_READBACK: &str = "PG_TEST_WORK_PLACES_NATIVE_READBACK";
    if env::var_os(NATIVE_READBACK).is_some() {
        let error = pg_worker_core::cargo_build_target::resolve_native(
            None,
            false,
            "fixture-host",
            pg_worker_core::cargo_build_target::Checkout::Absent("test"),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("missing build drives"),
            "{error}"
        );
        println!("native reader refused missing build drives");
        return;
    }
    let fixture = Fixture::new();
    fixture.registry(serde_json::json!({}));
    let runtime = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "mount_tests::general_apply_refuses_legacy_only_native_build_before_repairs",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", fixture.home.path())
        .env("PLANGRAPH_CARGO_TARGET_DIR", &fixture.build)
        .env(NATIVE_READBACK, "1")
        .output()
        .unwrap();
    assert!(
        runtime.status.success()
            && String::from_utf8_lossy(&runtime.stdout)
                .contains("native reader refused missing build drives"),
        "{runtime:?}"
    );
    let probe = fixture.record_package_probe();
    let apply = || fixture.cli(&["setup", "apply"]);
    refused(
        apply().env_remove("PG_TEST_BUILD_MOUNT"),
        "pg-spawnd-serve missing-build-drives",
    );
    assert!(!fixture.settings.exists());
    assert!(!fixture.settings.with_file_name("rust-build.env").exists());
    assert!(!probe.exists());

    fixture.native_mount(&fixture.mount);
    let (_, rows) = result(&mut apply());
    check_rows(&rows, "hand-writer-reaper.env installed");
    assert!(fixture.settings.is_file());
    assert!(probe.is_file());
}
