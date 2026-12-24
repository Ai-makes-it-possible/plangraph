//! A host whose fake user manager runs what the loaded unit definitions say.
use super::super::*;
#[path = "serve_fake.rs"]
mod fake;
use fake::{DAEMON, SYSTEMCTL};
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

/// A host with the fake manager; every process it still runs dies with the test.
pub(super) struct Host {
    pub(super) fixture: Fixture,
    pub(super) daemon: PathBuf,
    sockets: PathBuf,
}

impl Drop for Host {
    fn drop(&mut self) {
        let home = &self.fixture.home;
        let mark = home.to_str().unwrap().as_bytes();
        let files = [home.join("units"), home.clone()];
        for file in files.iter().flat_map(fs::read_dir).flatten().flatten() {
            let recorded = fs::read_to_string(file.path()).unwrap_or_default();
            for pid in recorded
                .lines()
                .filter_map(|line| line.trim().parse::<u32>().ok())
            {
                // A recycled PID belongs to no process of this host.
                let ours = ["cmdline", "environ"].iter().any(|name| {
                    fs::read(format!("/proc/{pid}/{name}"))
                        .is_ok_and(|bytes| bytes.windows(mark.len()).any(|part| part == mark))
                });
                if ours {
                    let _ = Command::new("kill").arg(pid.to_string()).status();
                }
            }
        }
        let _ = fs::remove_dir_all(&self.sockets);
    }
}

/// Wait for `done` and fail the test when it does not come.
pub(super) fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "no {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn alive(pid: &str) -> bool {
    fs::read_to_string(format!("/proc/{}/stat", pid.trim())).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .is_some_and(|(_, tail)| !tail.trim_start().starts_with('Z'))
    })
}

impl Host {
    pub(super) fn new() -> Self {
        let fixture = Fixture::new();
        for dir in [
            "units",
            "run/transient",
            ".local/bin",
            ".config/systemd/user",
        ] {
            fs::create_dir_all(fixture.home.join(dir)).unwrap();
        }
        let source = fixture.temp.path().join("daemon.rs");
        fs::write(&source, DAEMON).unwrap();
        let daemon = fixture.temp.path().join("daemon");
        let compiled = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .arg("--edition=2021")
            .arg("-o")
            .arg(&daemon)
            .arg(&source)
            .output()
            .unwrap();
        assert!(compiled.status.success(), "{compiled:?}");
        write_executable(fixture.tools.join("systemctl"), SYSTEMCTL);
        // A socket path holds about 100 bytes, which a long TMPDIR alone can use up.
        let made = Command::new("mktemp")
            .args(["-d", "/tmp/s-XXXXXX"])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let sockets = String::from_utf8(made.stdout).unwrap().trim().to_owned();
        fs::write(fixture.home.join("sockets"), &sockets).unwrap();
        Self {
            fixture,
            daemon,
            sockets: sockets.into(),
        }
    }

    /// Start a timer run without waiting for it.
    pub(super) fn spawn_run(&self, report: std::process::Stdio) -> std::process::Child {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env_clear()
            .env("PLANGRAPH_RESTART_STALE_SERVICES", "1")
            .env("HOME", &self.fixture.home)
            .env("CARGO_TARGET_DIR", self.fixture.home.join("target"))
            .env(
                "PLANGRAPH_CARGO_TARGET_DIR",
                self.fixture.home.join("target"),
            )
            .env("PATH", &self.fixture.tools)
            .args(["host-sync", "run"])
            .arg(&self.fixture.config)
            .stdout(report)
            .spawn()
            .unwrap()
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.fixture.home.join(name)
    }

    pub(super) fn touch(&self, name: &str) {
        fs::write(self.path(name), "").unwrap();
    }

    pub(super) fn unit_file(&self, name: &str) -> PathBuf {
        self.path(".config/systemd/user").join(name)
    }

    pub(super) fn transient(&self, unit: &str) -> PathBuf {
        self.path("run/transient").join(unit)
    }

    pub(super) fn wants(&self, unit: &str) -> PathBuf {
        self.unit_file("default.target.wants").join(unit)
    }

    /// Publish a new inode under the installed name, as an install does.
    pub(super) fn install(&self, bin: &str) {
        let path = self.path(".local/bin").join(bin);
        write_executable(path, fs::read(&self.daemon).unwrap());
    }

    pub(super) fn manager(&self, args: &[&str]) {
        let status = Command::new(self.fixture.tools.join("systemctl"))
            .arg("--user")
            .args(args)
            .env("HOME", &self.fixture.home)
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    }

    /// Start `unit` from its loaded definition and wait until it runs.
    pub(super) fn start(&self, unit: &str) {
        self.manager(&["daemon-reload"]);
        self.manager(&["start", unit]);
        wait_for(unit, || self.path(&format!("up-{unit}")).exists());
    }

    pub(super) fn pid(&self, unit: &str) -> String {
        fs::read_to_string(self.path(&format!("units/{unit}.pid")))
            .unwrap()
            .trim()
            .into()
    }

    pub(super) fn argv(&self, unit: &str) -> Vec<String> {
        fs::read_to_string(format!("/proc/{}/cmdline", self.pid(unit)))
            .unwrap()
            .split_terminator('\0')
            .map(str::to_owned)
            .collect()
    }

    pub(super) fn assert_runs(&self, unit: &str, bin: &str) {
        let running = fs::metadata(format!("/proc/{}/exe", self.pid(unit))).unwrap();
        let installed = fs::metadata(self.path(".local/bin").join(bin)).unwrap();
        assert_eq!(
            (running.dev(), running.ino()),
            (installed.dev(), installed.ino()),
            "{unit}"
        );
    }

    pub(super) fn sightings(&self) -> PathBuf {
        self.path(".local/state/plangraph/installed-not-live.json")
    }

    pub(super) fn seen(&self) -> Vec<String> {
        let seen: std::collections::BTreeMap<String, u64> =
            serde_json::from_slice(&fs::read(self.sightings()).unwrap()).unwrap();
        seen.into_keys().collect()
    }

    /// The IDs of the installed-not-live findings in the given state folder.
    pub(super) fn findings(&self, state: &str) -> Vec<String> {
        let root = self.path(".local/state/plangraph/oversight/inbox");
        let mut folders = vec![root];
        let mut ids = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.iter().any(|part| part == state) {
                    let finding: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                    if finding["check"] == "host-sync.installed-not-live" {
                        ids.push(finding["id"].as_str().unwrap().to_owned());
                    }
                }
            }
        }
        ids
    }
}
