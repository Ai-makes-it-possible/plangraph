//! Exercise fleet setup through the installed CLI with a private PATH and registry.
#![cfg(target_os = "linux")]
use pg_worker_core::executable_test_support::{write_executable, write_executable_with_mode};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt},
    path::{Path, PathBuf},
};

#[path = "setup_components/fixture.rs"]
mod fixture;
#[path = "setup_components/manifest.rs"]
mod manifest;
use fixture::Fixture;

const SENTINEL: &str = "setup-fixture-sensitive-sentinel";
const DUMP: &str = "keeper-dump-folder PG_KEEPER_BACKUP_DIR";
const PACKAGES: &str =
    "git gh jq curl ca-certificates build-essential clang pkg-config libssl-dev \
    unzip xz-utils python3 python3-dev python3-venv ripgrep bubblewrap openssh-client";
const EXECUTABLES: &str = "git gh jq curl cc clang pkg-config unzip xz rg bwrap ssh";

/// Require one exact, sanitized requirement row.
fn row(rows: &str, expected: &str) {
    assert!(
        rows.lines().any(|line| line == expected),
        "{expected}: {rows}"
    );
}

/// Empty home reports every miss, and the site probe observes metadata only.
#[test]
fn empty_home_reports_each_missing_requirement() {
    let fixture = Fixture::new();
    fixture.registry("coding-vm", true, true);
    let rows = fixture.run(&["check"], Some("DELL-BUILD"), 1);
    for package in PACKAGES.split_whitespace() {
        row(&rows, &format!("linux-packages {package} missing"));
    }
    row(&rows, "land-app land_app.issuer missing");
    row(&rows, "land-app land_app.key_file missing");
    row(&rows, &format!("{DUMP} missing"));
    assert_eq!(fs::read_dir(&fixture.home).unwrap().count(), 0);
    assert!(!fixture.calls().contains("apt "));

    let site = fixture.config.join("site.toml");
    let key = fixture.config.join(SENTINEL);
    let input = format!("[land_app]\nissuer = \"{SENTINEL}\"\nkey_file = {key:?}\n");
    fs::write(&site, input).unwrap();
    for (bytes, mode, expected, code) in [
        ("", 0o600, "missing", 1),
        (SENTINEL, 0o644, "missing", 1),
        (SENTINEL, 0o600, "ok", 0),
    ] {
        write_executable_with_mode(&key, bytes, mode);
        let rows = fixture.run(&["check", "--component", "land-app"], None, code);
        row(&rows, "land-app land_app.issuer ok");
        row(&rows, &format!("land-app land_app.key_file {expected}"));
    }
    fs::write(&site, format!("[land_app]\n{SENTINEL} = 'fixture'\n")).unwrap();
    let rows = fixture.run(&["check", "--component", "land-app"], None, 1);
    row(&rows, "land-app land_app.issuer invalid-site-config");
    row(&rows, "land-app land_app.key_file invalid-site-config");

    fs::write(&site, format!("[land_app]\nissuer = \"{SENTINEL}\"\n")).unwrap();
    let default_key = fixture.home.join(".config/plangraph/land-app.pem");
    fs::create_dir_all(default_key.parent().unwrap()).unwrap();
    write_executable_with_mode(&default_key, SENTINEL, 0o600);
    fixture.run(&["check", "--component", "land-app"], None, 0);
}

type FileSnapshot = (PathBuf, u64, u32, (i64, i64), Vec<u8>);

/// Record directory entries and metadata without counting access-time updates from reads.
fn snapshot(root: &Path) -> Vec<FileSnapshot> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(root).unwrap().map(Result::unwrap) {
        let path = entry.path();
        let meta = entry.metadata().unwrap();
        let bytes = if meta.is_dir() {
            entries.extend(snapshot(&path));
            Vec::new()
        } else {
            fs::read(&path).unwrap()
        };
        let ctime = (meta.ctime(), meta.ctime_nsec());
        entries.push((path, meta.ino(), meta.mode(), ctime, bytes));
    }
    entries.sort();
    entries
}

/// Apply probes before apt, performs only the missing work and re-probes on success.
#[test]
fn apply_repairs_only_missing_components_and_then_skips() {
    let fixture = Fixture::new();
    fixture.registry("ws-build", false, true);
    fixture.satisfy_other_packages();
    let rows = fixture.run(&["apply", "--dry-run"], None, 0);
    row(&rows, "linux-packages jq would-install");
    row(&rows, &format!("{DUMP} would-create"));
    row(&rows, "land-app out-of-scope");
    row(
        &rows,
        "fleet-msg ws-build would check sender and install a missing launcher during apply",
    );
    assert!(!fixture.dump.exists());
    assert_eq!(fs::read_dir(&fixture.home).unwrap().count(), 0);
    assert!(!fixture.calls().contains("apt "));
    fs::remove_file(fixture.config.join("hosts.json")).unwrap();
    fixture.run(&["apply", "--component", "bootstrap-files"], None, 0);
    fixture.registry("ws-build", false, true);
    for folder in ["code/plangraph/tools", ".local/bin"] {
        let directory = fixture.home.join(folder);
        fs::create_dir_all(&directory).unwrap();
        write_executable(
            directory.join("fleet-msg"),
            "#!/bin/sh\n[ \"$1\" = --help ]\n",
        );
    }
    let home = snapshot(&fixture.home);
    let rows = fixture.run(&["apply"], None, 0);
    row(&rows, "linux-packages jq installed");
    row(&rows, "fleet-msg ws-build ok");
    row(&rows, &format!("{DUMP} created"));
    assert_eq!(fixture.dump.metadata().unwrap().mode() & 0o777, 0o700);
    assert_eq!(fs::read_dir(&fixture.dump).unwrap().count(), 0);
    let calls = fixture.calls();
    let (before, after) = calls.split_once("apt ").unwrap();
    assert_eq!(before.matches("probe jq\n").count(), 2);
    assert!(after.lines().next().unwrap().ends_with("install -- jq"));
    assert!(after.lines().any(|line| line == "probe jq"));
    assert!(snapshot(&fixture.home) == home, "first apply changed home");
    let check = fixture.run(&["check"], None, 0);
    row(&check, "fleet-msg ws-build ok");
    let drive = snapshot(&fixture.drive);
    let rows = fixture.run(&["apply"], None, 0);
    row(&rows, "linux-packages jq ok");
    row(&rows, &format!("{DUMP} ok"));
    assert_eq!(fixture.calls().matches("apt ").count(), 1);
    assert!(snapshot(&fixture.home) == home, "repeat apply changed home");
    assert!(snapshot(&fixture.drive) == drive, "drive changed");
    fs::remove_file(fixture.bin.join("jq")).unwrap();
    for (flag, status) in [("incomplete", "incomplete"), ("busy", "retry")] {
        fs::write(fixture.root.path().join(flag), "").unwrap();
        let rows = fixture.run(&["apply", "--component", "linux-packages"], None, 2);
        row(&rows, &format!("linux-packages jq {status}"));
        fs::remove_file(fixture.root.path().join(flag)).unwrap();
    }

    fs::remove_dir(&fixture.dump).unwrap();
    fs::write(fixture.root.path().join("unmounted"), "").unwrap();
    let rows = fixture.run(&["apply", "--component", "keeper-dump-folder"], None, 2);
    row(&rows, &format!("{DUMP} mount-unavailable"));
    assert!(!fixture.dump.exists());
    fs::remove_file(fixture.root.path().join("unmounted")).unwrap();

    let outside = fixture.root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, &fixture.dump).unwrap();
    let rows = fixture.run(&["apply", "--component", "keeper-dump-folder"], None, 2);
    row(&rows, &format!("{DUMP} unsafe-directory"));
    assert!(fixture.dump.symlink_metadata().unwrap().is_symlink());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);

    fixture.registry("coding-vm", true, false);
    for (component, requirement) in [
        ("keeper-dump-folder", "PG_KEEPER_BACKUP_DIR"),
        ("land-app", "land_app.key_file"),
    ] {
        let rows = fixture.run(&["apply", "--component", component], None, 1);
        row(&rows, &format!("{component} {requirement} waiting"));
    }
}

/// Missing, broken, mismatched and inventory-only self entries refuse before any write.
#[test]
fn unknown_host_does_not_touch_home() {
    let fixture = Fixture::new();
    let registry_path = fixture.config.join("hosts.json");
    let registry = fixture.registry("ws-build", false, true);
    let mut unknown = registry.clone();
    unknown["self"] = json!("coding-vm");
    let mut inventory = registry.clone();
    let host = &mut inventory["hosts"][0];
    host["class"] = json!("server");
    host["caps"] = json!({"max_runs": 0, "max_writers": 0, "max_seats": 0,
        "max_sessions": 0, "mem_floor_mb": 1024});
    host["roles"] = json!([]);
    let bad_registry = "missing or invalid registry";
    for (contents, identity, reason) in [
        (None, None, bad_registry),
        (Some(SENTINEL.into()), None, bad_registry),
        (Some(unknown.to_string()), None, bad_registry),
        (
            Some(registry.to_string()),
            Some("coding-vm"),
            "registry identity mismatch",
        ),
        (Some(inventory.to_string()), None, "inventory-only identity"),
    ] {
        if let Some(contents) = contents {
            fs::write(&registry_path, contents).unwrap();
        } else {
            fs::remove_file(&registry_path).unwrap();
        }
        for args in [
            &["apply"][..],
            &["apply", "--component", "environment"][..],
            &["apply", "--component", "linux-packages"][..],
            &["apply", "--component", "keeper-dump-folder"][..],
        ] {
            let rows = fixture.run(args, identity, 2);
            row(&rows, &format!("setup host refused {reason}"));
            assert_eq!(fs::read_dir(&fixture.home).unwrap().count(), 0);
            assert!(!fixture.dump.exists());
            assert!(fixture.calls().is_empty());
        }
    }
}
