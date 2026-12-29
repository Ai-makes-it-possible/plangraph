//! Exercise fleet setup through the installed CLI with a private PATH and registry.
#![cfg(target_os = "linux")]
use pg_worker_core::executable_test_support::write_executable_with_mode;
use plangraph_cli::deploy_manifest::Manifest;
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt},
    path::{Path, PathBuf},
};

#[path = "setup_components/fixture.rs"]
mod fixture;
use fixture::Fixture;

const DEPLOY: &str = include_str!("../../../deploy/manifest.toml");

/// Setup shares the deployment parser and rejects undeclared shapes and literals.
#[test]
fn deployment_manifest_rejects_invalid_setup_components() {
    let manifest = Manifest::parse(DEPLOY).unwrap();
    for name in ["linux-packages", "land-app", "keeper-dump-folder"] {
        assert_eq!(manifest.setup_component(name).unwrap().name, name);
    }
    assert!(manifest.setup_component("Land-App").is_none());
    let declaration = r#"
[[setup_component]]
name = "linux-packages"
selector = { platform = "linux", roles = ["all"] }
kind = { type = "package", packages = [{ name = "jq", executable = "jq" }] }
"#;
    assert!(Manifest::parse(declaration).is_ok());
    assert!(Manifest::parse(&format!("{declaration}{declaration}")).is_err());
    for (old, new) in [
        ("linux-packages", "one-time"),
        ("linux-packages", "linux--packages"),
        ("linux-packages", "1-linux-packages"),
        ("linux-packages", "Linux-packages"),
        ("platform = \"linux\"", "platform = \"any\""),
        ("roles = [\"all\"]", "hosts = [\"../coding-vm\"]"),
        ("roles = [\"all\"]", "roles = [\"implement\"]"),
        ("roles = [\"all\"]", "roles = []"),
        ("executable = \"jq\"", "executable = \"/private/file\""),
        ("executable = \"jq\"", "value = \"fixture-value\""),
        ("name = \"jq\"", "name = \"--flag\""),
        ("type = \"package\"", "type = \"command\""),
        (
            "type = \"package\"",
            "type = \"package\", command = \"exec\"",
        ),
    ] {
        let invalid = declaration.replace(old, new);
        assert!(Manifest::parse(&invalid).is_err(), "{invalid}");
    }
    assert!(Manifest::parse(
        r#"[[setup_component]]
name = "land-app"
selector = { platform = "linux", hosts = ["coding-vm"] }
kind = { type = "site-presence", requirements = ["land_app.installation_id"] }
"#,
    )
    .is_err());
    assert!(Manifest::parse(
        r#"[[setup_component]]
name = "keeper-dump-folder"
selector = { platform = "linux", roles = ["keeper"] }
kind = { type = "directory", setting = "PG_KEEPER_BACKUP_DIR", path = "/private/file" }
"#,
    )
    .is_err());
}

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
    assert!(!fixture.dump.exists());
    assert_eq!(fs::read_dir(&fixture.home).unwrap().count(), 0);
    assert!(!fixture.calls().contains("apt "));
    fs::remove_file(fixture.config.join("hosts.json")).unwrap();
    fixture.run(&["apply", "--component", "bootstrap-files"], None, 0);
    fixture.registry("ws-build", false, true);
    let home = snapshot(&fixture.home);
    let rows = fixture.run(&["apply"], None, 0);
    row(&rows, "linux-packages jq installed");
    row(&rows, &format!("{DUMP} created"));
    assert_eq!(fixture.dump.metadata().unwrap().mode() & 0o777, 0o700);
    assert_eq!(fs::read_dir(&fixture.dump).unwrap().count(), 0);
    let calls = fixture.calls();
    let (before, after) = calls.split_once("apt ").unwrap();
    assert_eq!(before.matches("probe jq\n").count(), 2);
    assert!(after.lines().next().unwrap().ends_with("install -- jq"));
    assert!(after.lines().any(|line| line == "probe jq"));
    assert!(snapshot(&fixture.home) == home, "first apply changed home");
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

/// Prepare a keeper with verified rename evidence and discoverable local quota data.
fn telemetry_fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.registry("fixture", true, false);
    fs::create_dir_all(fixture.home.join("code/plangraph")).unwrap();
    let config = fixture.home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("throughput.env"),
        "PLANGRAPH_THROUGHPUT_REPO=Former/Repo\nPLANGRAPH_THROUGHPUT_PROJECT=operator\n",
    )
    .unwrap();
    let quota = fixture.home.join(".omniroute");
    fs::create_dir(&quota).unwrap();
    rusqlite::Connection::open(quota.join("storage.sqlite"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE quota_snapshots(id,provider,connection_id,window_key,
            remaining_percentage,is_exhausted,next_reset_at,created_at);",
        )
        .unwrap();
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("git"),
        "#!/bin/sh\nprintf '%s\\n' https://github.com/fixture/repo.git\n",
    );
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("gh"),
        "#!/bin/sh\nprintf '%s\\n' '{\"data\":{\"repository\":{\"nameWithOwner\":\"Fixture/Repo\"}}}'\n",
    );
    fixture
}

/// Check and dry run expose distinct actions and leave every settings file untouched.
#[test]
fn telemetry_setup_check_and_dry_run_write_nothing() {
    let fixture = telemetry_fixture();
    let before = snapshot(&fixture.home);
    let check = fixture.run(&["check", "--component", "telemetry"], None, 1);
    row(&check, "telemetry PLANGRAPH_THROUGHPUT_REPO renamed");
    row(&check, "telemetry PLANGRAPH_THROUGHPUT_RUNS missing");
    assert_eq!(snapshot(&fixture.home), before);
    let dry = fixture.run(&["apply", "--component", "telemetry", "--dry-run"], None, 0);
    row(
        &dry,
        "telemetry PLANGRAPH_THROUGHPUT_REPO would-repair-rename",
    );
    row(&dry, "telemetry PLANGRAPH_WEEKLY_EVIDENCE_DIR would-add");
    assert_eq!(snapshot(&fixture.home), before);
}

/// Apply refreshes all configured units through the installed setup command.
#[test]
fn telemetry_setup_apply_preserves_operator_settings() {
    let fixture = telemetry_fixture();
    let rows = fixture.run(&["apply", "--component", "telemetry"], None, 0);
    row(&rows, "telemetry PLANGRAPH_THROUGHPUT_REPO repaired-rename");
    row(&rows, "telemetry PLANGRAPH_WEEKLY_EVIDENCE_DIR added");
    let path = fixture.home.join(".config/plangraph/throughput.env");
    let installed = fs::read_to_string(&path).unwrap();
    assert!(installed.contains("PLANGRAPH_THROUGHPUT_PROJECT=operator\n"));
    assert!(installed.contains("PLANGRAPH_THROUGHPUT_FORMER_REPO=\"Former/Repo\""));
    let check = fixture.run(&["check", "--component", "telemetry"], None, 0);
    row(&check, "telemetry PLANGRAPH_THROUGHPUT_REPO ok");
    assert_eq!(fs::read_to_string(&path).unwrap(), installed);

    let operator_spelling = installed.replace("REPO=\"fixture/repo\"", "REPO=\"Fixture/Repo\"");
    fs::write(&path, &operator_spelling).unwrap();
    let rows = fixture.run(&["apply", "--component", "telemetry"], None, 0);
    row(&rows, "telemetry PLANGRAPH_THROUGHPUT_REPO ok");
    assert_eq!(fs::read_to_string(path).unwrap(), operator_spelling);
}

/// An invalid weekly file still leaves the collector's rows visible in the setup result.
#[test]
fn telemetry_setup_keeps_successful_rows_on_invalid_encoding() {
    let fixture = telemetry_fixture();
    let weekly = fixture.home.join(".config/plangraph/five-numbers.env");
    fs::write(&weekly, [0xff]).unwrap();
    let rows = fixture.run(&["apply", "--component", "telemetry"], None, 2);
    row(&rows, "telemetry PLANGRAPH_THROUGHPUT_REPO repaired-rename");
    row(&rows, "telemetry five-numbers.env invalid-encoding");
    assert_eq!(fs::read(weekly).unwrap(), [0xff]);
}

/// With no usable origin or stored repository, setup only prepares the weekly settings.
#[test]
fn telemetry_setup_withholds_unusable_collector_file() {
    let fixture = telemetry_fixture();
    let collector = fixture.home.join(".config/plangraph/throughput.env");
    fs::remove_file(&collector).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("git"),
        "#!/bin/sh\nexit 1\n",
    );
    let rows = fixture.run(&["apply", "--component", "telemetry"], None, 1);
    row(
        &rows,
        "telemetry PLANGRAPH_THROUGHPUT_REPO checkout-origin-unavailable",
    );
    row(&rows, "telemetry PLANGRAPH_WEEKLY_EVIDENCE_DIR added");
    assert!(!collector.exists());

    let path = std::env::join_paths(
        std::iter::once(fixture.bin.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let install = std::process::Command::new(env!("CARGO_BIN_EXE_host-sync"))
        .env("HOME", &fixture.home)
        .env("PATH", path)
        .env_remove("XDG_STATE_HOME")
        .args(["--install-env", "throughput"])
        .output()
        .unwrap();
    assert!(!install.status.success(), "{install:?}");
    let stderr = String::from_utf8_lossy(&install.stderr);
    assert!(
        stderr.contains(&format!(
            "cannot read origin in {}",
            fixture.home.join("code/plangraph").display()
        )),
        "{stderr}"
    );
}

#[path = "setup_components/telemetry_origin.rs"]
mod telemetry_origin;

#[path = "setup_components/owner_web.rs"]
mod owner_web;
