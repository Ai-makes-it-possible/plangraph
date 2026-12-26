//! The private home, configuration and scripted `systemctl` the fleet setup tests run in.
use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command};

/// Units are files under `enabled/` and `active/`; every call is recorded.
const SYSTEMCTL: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FIXTURE/calls"
shift
verb=$1
for unit in "$@"; do :; done
case "$verb" in
  show-environment) [ ! -f "$FIXTURE/no-systemd" ] ;;
  daemon-reload) [ ! -f "$FIXTURE/fail-reload" ] ;;
  is-enabled) [ -f "$FIXTURE/enabled/$unit" ] ;;
  is-active) [ -f "$FIXTURE/active/$unit" ] ;;
  enable) : > "$FIXTURE/enabled/$unit"; : > "$FIXTURE/active/$unit" ;;
  disable) /bin/rm -f "$FIXTURE/enabled/$unit" "$FIXTURE/active/$unit" ;;
  stop) /bin/rm -f "$FIXTURE/active/$unit" ;;
  start) [ ! -f "$FIXTURE/fail-start" ] ;;
  *) exit 9 ;;
esac
"#;

/// A private home, configuration and `systemctl` for one test.
pub(super) struct Fixture {
    pub(super) root: tempfile::TempDir,
    pub(super) home: PathBuf,
    pub(super) config: PathBuf,
}

impl Fixture {
    /// A registered Linux host with the deployment role `keeper`.
    pub(super) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let config = root.path().join("config");
        for dir in ["home", "config/plangraph", "bin", "enabled", "active"] {
            fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        write_executable(root.path().join("bin/systemctl"), SYSTEMCTL);
        let fixture = Self { root, home, config };
        fixture.registry(json!({}));
        fixture
    }

    /// Write the registry entry of this host with extra settings.
    pub(super) fn registry(&self, mut env: Value) {
        env["PG_HOST_ROLES"] = json!("keeper");
        let registry = json!({
            "version": 1,
            "self": "tower-1",
            "hosts": [{
                "id": "tower-1", "aliases": [], "transport": "local", "env": env,
                "os": "linux", "state_dir": self.root.path().join("state"),
                "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1,
                         "mem_floor_mb": 1024},
                "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1024,
                "roles": ["implement"], "repos": {}
            }]
        });
        fs::write(
            self.config.join("plangraph/hosts.json"),
            registry.to_string(),
        )
        .unwrap();
    }

    /// Run the shipped binary for one component and require its exit code.
    pub(super) fn run(&self, mode: &str, component: &str, code: i32) -> String {
        self.setup(&[mode, "--component", component], code)
    }

    /// What an apply of one component would do.
    pub(super) fn dry_run(&self, component: &str) -> String {
        self.setup(&["apply", "--component", component, "--dry-run"], 0)
    }

    /// Run `setup` with these arguments and require its exit code.
    fn setup(&self, args: &[&str], code: i32) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env_clear()
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("PATH", self.root.path().join("bin"))
            .env("FIXTURE", self.root.path())
            .current_dir(self.root.path())
            .arg("setup")
            .args(args)
            .output()
            .unwrap();
        let rows = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {rows}");
        rows
    }

    /// The `systemctl` calls so far, one per line.
    pub(super) fn calls(&self) -> String {
        fs::read_to_string(self.root.path().join("calls")).unwrap_or_default()
    }

    /// A file under the root; several of them steer the scripted `systemctl`.
    pub(super) fn flag(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// A file under the user unit directory.
    pub(super) fn unit(&self, name: &str) -> PathBuf {
        self.home.join(".config/systemd/user").join(name)
    }

    /// A file under the opencode configuration directory.
    pub(super) fn opencode(&self, name: &str) -> PathBuf {
        self.config.join("opencode").join(name)
    }
}

/// Require one exact row.
pub(super) fn row(rows: &str, expected: &str) {
    assert!(
        rows.lines().any(|line| line == expected),
        "{expected}: {rows}"
    );
}
