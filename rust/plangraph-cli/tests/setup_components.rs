//! Exercise fleet setup through the installed CLI with a private PATH and registry.
#![cfg(target_os = "linux")]
use pg_worker_core::executable_test_support::{write_executable, write_executable_with_mode};
use plangraph_cli::deploy_manifest::Manifest;
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt},
    path::{Path, PathBuf},
    process::Command,
};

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

struct Fixture {
    root: tempfile::TempDir,
    home: PathBuf,
    config: PathBuf,
    bin: PathBuf,
    drive: PathBuf,
    dump: PathBuf,
}

impl Fixture {
    /// Put home, site projection, work boundary and command doubles in sibling folders.
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let config = root.path().join("config/plangraph");
        let bin = root.path().join("bin");
        let drive = root.path().join("drive");
        let dump = drive.join(SENTINEL);
        for dir in [&home, &config, &bin, &drive.join("plangraph/worktrees")] {
            fs::create_dir_all(dir).unwrap();
        }
        write_executable(
            bin.join("dpkg-query"),
            r#"#!/bin/sh
printf 'probe %s\n' "${4}" >> "$FIXTURE/calls"
case "$3" in --) ;; *) exit 9 ;; esac
if [ -f "$FIXTURE/installed/$4" ]; then printf installed; exit 0; fi
if [ "$4" = jq ]; then printf config-files; exit 0; fi
printf '%s\n' setup-fixture-sensitive-sentinel >&2
exit 1
"#,
        );
        write_executable(
            bin.join("apt-get"),
            r#"#!/bin/sh
printf 'apt %s\n' "$*" >> "$FIXTURE/calls"
[ "$DEBIAN_FRONTEND" = noninteractive ] && [ "${*##* install -- }" = jq ] || exit 9
printf '%s\n' setup-fixture-sensitive-sentinel >&2
printf '%s\n' setup-fixture-sensitive-sentinel
[ ! -f "$FIXTURE/busy" ] || exit 100
[ ! -f "$FIXTURE/incomplete" ] || exit 0
: > "$FIXTURE/installed/jq"
/bin/mv "$FIXTURE/jq" "$PATH/jq"
"#,
        );
        write_executable(
            bin.join("mountpoint"),
            r#"#!/bin/sh
printf 'mount\n' >> "$FIXTURE/calls"
[ "$3" = "$FIXTURE/drive" ] && [ ! -f "$FIXTURE/unmounted" ]
"#,
        );
        fs::create_dir(root.path().join("installed")).unwrap();
        Self {
            root,
            home,
            config,
            bin,
            drive,
            dump,
        }
    }

    /// Designate a self entry with optional deployment role and copy setting.
    fn registry(&self, id: &str, keeper: bool, copy: bool) -> Value {
        let env = if copy {
            json!({"PG_KEEPER_BACKUP_DIR": self.dump})
        } else {
            json!({})
        };
        let mut registry = json!({
            "version": 1,
            "self": id,
            "hosts": [{
                "id": id, "aliases": ["dell-build"], "transport": "local", "env": env,
                "os": "linux", "state_dir": self.root.path().join("state"),
                "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1,
                         "mem_floor_mb": 1024},
                "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1024,
                "roles": ["implement"], "repos": {}
            }]
        });
        if keeper {
            registry["hosts"][0]["env"]["PG_HOST_ROLES"] = json!("keeper");
        }
        fs::write(self.config.join("hosts.json"), registry.to_string()).unwrap();
        fs::write(
            self.config.join("host-profile.toml"),
            format!(
                "host = \"{id}\"\n[[drives]]\npath = {:?}\nroles = [\"worktree\"]\norder = 1\n",
                self.drive
            ),
        )
        .unwrap();
        registry
    }

    /// Install fixture probes for all requirements other than jq.
    fn satisfy_other_packages(&self) {
        for package in PACKAGES.split_whitespace().filter(|name| *name != "jq") {
            fs::write(self.root.path().join("installed").join(package), "").unwrap();
        }
        for name in EXECUTABLES.split_whitespace().filter(|name| *name != "jq") {
            write_executable(self.bin.join(name), "#!/bin/sh\nexit 0\n");
        }
        write_executable(self.root.path().join("jq"), "#!/bin/sh\nexit 0\n");
    }

    /// Invoke the shipped binary with only fixture-owned paths and configuration.
    fn run(&self, args: &[&str], identity: Option<&str>, code: i32) -> String {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .env_clear()
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.config.parent().unwrap())
            .env("PLANGRAPH_SITE_CONFIG", self.config.join("site.toml"))
            .env("PATH", &self.bin)
            .env("FIXTURE", self.root.path())
            .current_dir(self.root.path())
            .arg("setup")
            .args(args);
        if let Some(id) = identity {
            command.env("PLANGRAPH_HOST_NAME", id);
        }
        let output = command.output().unwrap();
        for stream in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(stream).contains(SENTINEL));
        }
        let rows = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {rows}");
        rows
    }

    /// Read recorded subprocesses, including probes made before apt.
    fn calls(&self) -> String {
        fs::read_to_string(self.root.path().join("calls")).unwrap_or_default()
    }
}

/// Require one exact, sanitized requirement row.
fn row(rows: &str, expected: &str) {
    assert!(
        rows.lines().any(|line| line == expected),
        "{expected}: {rows}"
    );
}

/// Register a host that takes no writer work, which keeps the fleet sampler out of scope.
/// `setup_fleet_series.rs` covers that component on writer hosts.
fn register_without_writers(fixture: &Fixture, id: &str, keeper: bool, copy: bool) {
    let mut registry = fixture.registry(id, keeper, copy);
    registry["hosts"][0]["roles"] = json!(["review"]);
    fs::write(fixture.config.join("hosts.json"), registry.to_string()).unwrap();
}

/// Empty home reports every miss, and the site probe observes metadata only.
#[test]
fn empty_home_reports_each_missing_requirement() {
    let fixture = Fixture::new();
    register_without_writers(&fixture, "coding-vm", true, true);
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
    register_without_writers(&fixture, "ws-build", false, true);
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
    register_without_writers(&fixture, "ws-build", false, true);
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
