use super::{check_rows, refused, result, Fixture};
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::symlink, path::Path};

const TIP: &str = "1111111111111111111111111111111111111111";
const RUST_TREE: &str = "2222222222222222222222222222222222222222";
const CLI_BLOB: &str = "3333333333333333333333333333333333333333";
const MANIFEST: &str = r#"
[[binary]]
package = "fixture"
bin = "fixture-hook"
hosts = ["all"]
first_run = "fixture runs"
"#;
const HOOKS: &str = r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"~/.local/bin/fixture-hook"}]}]}}"#;
const BINARY: &[u8] = b"synthetic release binary\n";

/// Supply committed blobs without initializing, changing, or fetching a Git repository.
fn fixture_git(home: &Path) {
    let script = format!(
        r#"#!/bin/sh
case "$1:$2:$5" in
  rev-parse:--verify:*)
    case "$3:$4" in
      refs/remotes/origin/main:|--end-of-options:{TIP}^{{commit}}) printf '%s\n' '{TIP}' ;;
      *) exit 2 ;;
    esac ;;
  ls-tree:-z:rust) printf '040000 tree %s\trust\000' '{RUST_TREE}' ;;
  ls-tree:-z:deploy) printf '040000 tree %s\tdeploy\000' '{RUST_TREE}' ;;
  ls-tree:-z:deploy/manifest.toml) printf '100644 blob %s\tdeploy/manifest.toml\000' '{RUST_TREE}' ;;
  ls-tree:-z:.claude/settings.json) printf '100644 blob %s\t.claude/settings.json\000' '{TIP}' ;;
  ls-tree:-z:rust/plangraph-cli/Cargo.toml) printf '100644 blob %s\trust/plangraph-cli/Cargo.toml\000' '{CLI_BLOB}' ;;
  ls-tree:-z:deploy/exceptions.toml) ;;
  show:{TIP}:*)
    case "$2" in
      {TIP}:rust/Cargo.toml) printf '[workspace]\nmembers = ["fixture"]\n' ;;
      {TIP}:rust/fixture/Cargo.toml)
        printf '[package]\nname = "fixture"\n[package.metadata.plangraph]\nhost-binaries = ["plangraph", "pg-spawnd", "pg-disk-hygiene", "fixture-worker"]\noptional-host-binaries = ["fixture-keeper"]\n' ;;
      *) exit 2 ;;
    esac ;;
  cat-file:blob:*)
    case "$3" in
      '{RUST_TREE}') printf '%s' '{MANIFEST}' ;;
      '{TIP}') printf '%s' '{HOOKS}' ;;
      '{CLI_BLOB}') printf '[package]\nname = "plangraph-cli"\n' ;;
      *) exit 2 ;;
    esac ;;
  *) exit 2 ;;
esac
"#
    );
    write_private_executable(home.join("git"), script.as_bytes());
}

fn verified_release(fixture: &Fixture) -> (Value, Value) {
    let home = fixture.home.path();
    let repo = home.join("checkout");
    let state = home.join("build-state");
    let bin = home.join("build-bin");
    for dir in [&repo, &state, &bin, &home.join("shared")] {
        fs::create_dir(dir).unwrap();
    }
    fixture_git(home);
    fs::write(state.join("release-install.lock"), "").unwrap();
    for name in [
        "plangraph",
        "pg-spawnd",
        "pg-disk-hygiene",
        "fixture-worker",
        "fixture-hook",
    ] {
        write_private_executable(bin.join(name), BINARY);
    }
    let manifest = format!("{:x}", Sha256::digest(MANIFEST.as_bytes()));
    let stamp = format!(
        "{:x}",
        Sha256::digest(format!(
            "deploy-release-v1\n{RUST_TREE}\n{manifest}\nabsent"
        )),
    );
    let artifact = json!({
        "sha256": format!("{:x}", Sha256::digest(BINARY)),
        "release_stamp": stamp,
    });
    (
        json!({
            "repo": repo, "shared_state": home.join("shared"), "github_repo": "example/fixture",
            "host": "fixture-host", "canary": "fixture-host",
            "whoami": ["keeper", "whoami"], "spawn": ["spawn", "--dry-run"],
            "build_host": {"state_dir": state, "bin_dir": bin},
        }),
        json!({
            "schema": 2, "build_head": TIP, "rust_tree": RUST_TREE,
            "binaries": {
                "plangraph": artifact, "pg-spawnd": artifact,
                "pg-disk-hygiene": artifact, "fixture-worker": artifact, "fixture-hook": artifact,
            },
        }),
    )
}

#[test]
fn general_setup_accepts_verified_build_host_without_local_cargo() {
    let fixture = Fixture::new();
    fixture.native_mount(&fixture.mount);
    fixture.registry(json!({}));
    write_private_executable(
        fixture.home.path().join("dpkg-query"),
        b"#!/bin/sh\nexit 1\n",
    );
    let policy = fixture.settings.with_file_name("host-sync.json");
    let service = fixture.settings.with_file_name("host-sync.env");
    let (mut config, mut receipt) = verified_release(&fixture);
    let record = fixture
        .home
        .path()
        .join("build-state/release-built-tree.json");
    fs::write(&policy, config.to_string()).unwrap();
    fs::write(&record, receipt.to_string()).unwrap();
    fs::write(&service, "").unwrap();
    let run = || fixture.cli(&["setup", "apply", "--dry-run"]);

    let (code, rows) = result(&mut run());
    assert_eq!(code, 0, "{rows}");
    check_rows(&rows, "rust-build");
    check_rows(&rows, "PLANGRAPH_CARGO_TARGET_DIR would-add");
    assert!(!fixture.settings.exists());

    let config_target = fixture.home.path().join("release-policy.json");
    fs::rename(&policy, &config_target).unwrap();
    symlink(&config_target, &policy).unwrap();
    assert_eq!(result(&mut run()).0, 0);

    // Stop after work-place preflight in Apply even if the fixture reaches fleet dispatch.
    fs::remove_file(fixture.settings.with_file_name("hosts.json")).unwrap();
    let (code, rows) = result(&mut fixture.cli(&["setup", "apply"]));
    assert_eq!(code, 2, "{rows}");
    check_rows(&rows, "setup host refused missing or invalid registry");
    assert!(!fixture.settings.exists());
    fixture.registry(json!({}));

    receipt["activated_head"] = json!(RUST_TREE);
    fs::write(&record, receipt.to_string()).unwrap();
    refused(&mut run(), "release-cargo-target-missing");
    receipt["activated_head"] = json!(TIP);
    fs::write(&record, receipt.to_string()).unwrap();
    let binary = fixture.home.path().join("build-bin/fixture-worker");
    fs::write(&binary, b"changed binary").unwrap();
    let (code, rows) = result(&mut run());
    assert_ne!(code, 0, "{rows}");
    check_rows(&rows, "invalid-build-host-release");
    fs::write(binary, BINARY).unwrap();

    receipt["binaries"]
        .as_object_mut()
        .unwrap()
        .remove("fixture-hook");
    fs::write(&record, receipt.to_string()).unwrap();
    refused(&mut run(), "release-cargo-target-missing");
    fs::remove_file(&record).unwrap();
    refused(&mut run(), "release-cargo-target-missing");
    config.as_object_mut().unwrap().remove("build_host");
    fs::write(policy, config.to_string()).unwrap();
    refused(&mut run(), "release-cargo-target-missing");
}

#[test]
fn general_apply_refuses_a_verified_receipt_missing_a_controller() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    let (config, mut receipt) = verified_release(&fixture);
    receipt["binaries"]
        .as_object_mut()
        .unwrap()
        .remove("pg-spawnd");
    fs::write(fixture.settings.with_file_name("host-sync.env"), "").unwrap();
    fs::write(
        fixture.settings.with_file_name("host-sync.json"),
        config.to_string(),
    )
    .unwrap();
    fs::write(
        fixture
            .home
            .path()
            .join("build-state/release-built-tree.json"),
        receipt.to_string(),
    )
    .unwrap();
    let (code, rows) = result(&mut fixture.cli(&["setup", "apply"]));
    assert_eq!(code, 2, "{rows}");
    check_rows(&rows, "plangraph-host-sync invalid-build-host-release");
    assert!(!fixture.settings.exists());
    assert!(!fixture.settings.with_file_name("rust-build.env").exists());
}

#[test]
fn general_apply_requires_cleaner_and_other_marked_release_artifacts() {
    let fixture = Fixture::new();
    fixture.native_mount(&fixture.mount);
    fixture.registry(json!({}));
    let probe = fixture.record_package_probe();
    let (config, complete) = verified_release(&fixture);
    let service = fixture.settings.with_file_name("host-sync.env");
    let policy = fixture.settings.with_file_name("host-sync.json");
    let record = fixture
        .home
        .path()
        .join("build-state/release-built-tree.json");
    fs::write(&service, "").unwrap();
    fs::write(&policy, config.to_string()).unwrap();
    let apply = || fixture.cli(&["setup", "apply"]);
    for missing in ["pg-disk-hygiene", "fixture-worker"] {
        let mut receipt = complete.clone();
        receipt["binaries"]
            .as_object_mut()
            .unwrap()
            .remove(missing)
            .unwrap();
        fs::write(&record, receipt.to_string()).unwrap();
        let (code, rows) = result(&mut apply());
        assert_eq!(code, 2, "{missing}: {rows}");
        check_rows(&rows, "plangraph-host-sync invalid-build-host-release");
        assert!(!fixture.settings.exists());
        assert!(!fixture.settings.with_file_name("rust-build.env").exists());
        assert!(!probe.exists());
    }

    fs::write(&record, complete.to_string()).unwrap();
    let (_, rows) = result(&mut apply());
    check_rows(&rows, "hand-writer-reaper.env installed");
    assert!(fixture.settings.is_file());
    assert!(probe.is_file());
    assert_eq!(fs::read_to_string(service).unwrap(), "");
}

#[test]
fn local_release_refuses_checkout_relative_overlap() {
    let fixture = Fixture::new();
    let service = fixture.settings.with_file_name("host-sync.env");
    let checkout = fixture.home.path().join("checkout");
    let in_checkout = checkout.join("rust/target");
    fs::create_dir_all(&in_checkout).unwrap();
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    fs::write(
        fixture.settings.with_file_name("host-sync.json"),
        json!({
            "repo": checkout, "shared_state": fixture.home.path().join("shared"),
            "github_repo": "example/fixture", "host": "fixture-host", "canary": "fixture-host",
            "whoami": ["keeper", "whoami"], "spawn": ["spawn", "--dry-run"],
        })
        .to_string(),
    )
    .unwrap();
    fixture.site(&in_checkout, &[]);
    fs::write(&service, "CARGO_TARGET_DIR=target\n").unwrap();
    refused(&mut fixture.preview(), "release-cargo-target-differs");
}
