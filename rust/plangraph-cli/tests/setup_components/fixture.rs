use super::{EXECUTABLES, PACKAGES, SENTINEL};
use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command};

pub(super) struct Fixture {
    pub(super) root: tempfile::TempDir,
    pub(super) home: PathBuf,
    pub(super) config: PathBuf,
    pub(super) bin: PathBuf,
    pub(super) drive: PathBuf,
    pub(super) dump: PathBuf,
}

impl Fixture {
    /// Put home, site projection, work boundary and command doubles in sibling folders.
    pub(super) fn new() -> Self {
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
    pub(super) fn registry(&self, id: &str, keeper: bool, copy: bool) -> Value {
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
    pub(super) fn satisfy_other_packages(&self) {
        for package in PACKAGES.split_whitespace().filter(|name| *name != "jq") {
            fs::write(self.root.path().join("installed").join(package), "").unwrap();
        }
        for name in EXECUTABLES.split_whitespace().filter(|name| *name != "jq") {
            write_executable(self.bin.join(name), "#!/bin/sh\nexit 0\n");
        }
        write_executable(self.root.path().join("jq"), "#!/bin/sh\nexit 0\n");
    }

    /// Configure the shipped setup command with fixture-owned paths and identity.
    pub(super) fn command(&self, args: &[&str], identity: Option<&str>) -> Command {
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
        command
    }

    /// Verify the exit code, accounting for the local WSL check in full setup.
    pub(super) fn run(&self, args: &[&str], identity: Option<&str>, code: i32) -> String {
        let full = code < 2 && matches!(args, ["check"] | ["apply"] | ["apply", "--dry-run"]);
        let interop_code = if full {
            let check = self
                .command(&["check", "--component", "wsl-interop"], None)
                .output()
                .unwrap();
            match (args.contains(&"--dry-run"), check.status.code()) {
                (_, Some(0)) | (true, Some(1)) => 0,
                (false, Some(1)) => 1,
                (_, Some(2)) => 2,
                (_, code) => panic!("unexpected WSL check exit code {code:?}"),
            }
        } else {
            0
        };
        let output = self.command(args, identity).output().unwrap();
        for stream in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(stream).contains(SENTINEL));
        }
        let rows = String::from_utf8(output.stdout).unwrap();
        if full {
            assert_eq!(
                rows.lines()
                    .filter(|line| line.starts_with("wsl-interop "))
                    .count(),
                1,
                "{rows}"
            );
        }
        assert_eq!(
            output.status.code(),
            Some(code.max(interop_code)),
            "{args:?}: {rows}"
        );
        rows
    }

    /// Read recorded subprocesses, including probes made before apt.
    pub(super) fn calls(&self) -> String {
        fs::read_to_string(self.root.path().join("calls")).unwrap_or_default()
    }
}
