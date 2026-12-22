//! What host sync installs is what runs: the spawner unit and the restart of replaced services.
use super::*;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SPAWND: &str = "pg-spawnd-serve.service";
const KEEPER: &str = "plangraph-keeper.service";
const IDLE: &str = "plangraph-state-shadow@idle.service";
const BUSY: &str = "plangraph-state-shadow@busy.service";

/// A real executable, so `/proc/<pid>/exe` names the file the manager started.
const DAEMON: &str = r##"
use std::{env, fs, process::{exit, Command}, thread, time::Duration};
fn main() {
    let home = env::var("HOME").unwrap_or_default();
    match env::args().nth(1).as_deref() {
        Some("--version") => println!("pg-spawnd 0.1.0"),
        Some("serve") => {
            let unit = env::var("UNIT").unwrap_or_default();
            if fs::metadata(format!("{home}/busy-{unit}")).is_ok() {
                let mut work = Command::new("/usr/bin/sleep").arg("120").spawn().unwrap();
                fs::write(format!("{home}/work.pid"), work.id().to_string()).unwrap();
                let _ = work.wait();
            }
            thread::sleep(Duration::from_secs(120));
        }
        Some("ready") => {
            let reply = fs::read_to_string(format!("{home}/ready-reply")).unwrap_or_else(|_| {
                r#"{"status":"ready","version":"pg-spawnd 0.1.0","checks":{}}"#.into()
            });
            println!("{reply}");
            exit(i32::from(reply.contains("unready")));
        }
        _ => {}
    }
}
"##;

/// A user manager for the units recorded under `$HOME/units`.
const SYSTEMCTL: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/commands"
dir="$HOME/units"
case "$*" in
  *list-units*--state=running*)
    for file in "$dir"/*.pid; do
      [ -f "$file" ] || continue
      name=${file##*/}; echo "${name%.pid} loaded active running fixture"
    done
    exit 0 ;;
esac
unit=
for arg in "$@"; do case "$arg" in *.service) unit=$arg ;; esac; done
[ -f "$dir/$unit.exec" ] || exit 0
pid() { [ -f "$dir/$unit.pid" ] && /usr/bin/cat "$dir/$unit.pid"; }
halt() { if [ -f "$dir/$unit.pid" ]; then kill "$(pid)" 2>/dev/null; /usr/bin/rm -f "$dir/$unit.pid"; fi; }
boot() { UNIT=$unit "$(/usr/bin/cat "$dir/$unit.exec")" serve </dev/null >/dev/null 2>&1 & echo $! > "$dir/$unit.pid"; }
case "$2" in
  show)
    if [ -f "$dir/$unit.transient" ]; then echo Transient=yes; else echo Transient=no; fi
    echo "MainPID=$(pid || echo 0)" ;;
  stop)
    for conf in "$HOME/.config/systemd/user/$unit".d/*.conf; do
      /usr/bin/grep -q '^KillMode=process$' "$conf" 2>/dev/null && : > "$HOME/runs-kept"
    done
    halt; /usr/bin/rm -f "$dir/$unit.transient" "$dir/$unit.enabled" ;;
  restart) halt; boot ;;
  start) [ -f "$dir/$unit.pid" ] || boot ;;
  enable) : > "$dir/$unit.enabled" ;;
  disable) /usr/bin/rm -f "$dir/$unit.enabled" ;;
  is-enabled)
    if [ -f "$dir/$unit.transient" ]; then echo transient
    elif [ -f "$dir/$unit.enabled" ]; then echo enabled
    else echo disabled; exit 1; fi ;;
  is-active) if [ -f "$dir/$unit.pid" ]; then echo active; else echo inactive; exit 3; fi ;;
esac
exit 0
"#;

/// A host with the fake manager; every process it still runs dies with the test.
struct Host {
    fixture: Fixture,
    daemon: PathBuf,
    children: Vec<std::process::Child>,
}

impl Drop for Host {
    fn drop(&mut self) {
        let home = &self.fixture.home;
        let units = fs::read_dir(home.join("units")).into_iter().flatten();
        let pids = units
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "pid"))
            .chain([home.join("work.pid")]);
        for file in pids {
            if let Ok(pid) = fs::read_to_string(file) {
                let _ = Command::new("kill").arg(pid.trim()).status();
            }
        }
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Host {
    fn new() -> Self {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.home.join("units")).unwrap();
        fs::create_dir_all(fixture.home.join(".local/bin")).unwrap();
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
        Self {
            fixture,
            daemon,
            children: Vec::new(),
        }
    }

    fn state(&self, name: &str) -> PathBuf {
        self.fixture.home.join("units").join(name)
    }

    /// Publish a new inode under the installed name, as an install does.
    fn install(&self, bin: &str) {
        let path = self.fixture.home.join(".local/bin").join(bin);
        write_executable(path, fs::read(&self.daemon).unwrap());
    }

    fn start(&mut self, unit: &str, bin: &str) {
        let exe = self.fixture.home.join(".local/bin").join(bin);
        let child = pg_worker_core::stall::spawn_retrying(
            Command::new(&exe)
                .arg("serve")
                .env("HOME", &self.fixture.home)
                .env("UNIT", unit),
        )
        .unwrap();
        fs::write(self.state(&format!("{unit}.exec")), exe.to_str().unwrap()).unwrap();
        fs::write(self.state(&format!("{unit}.pid")), child.id().to_string()).unwrap();
        fs::write(self.state(&format!("{unit}.enabled")), "").unwrap();
        self.children.push(child);
    }

    fn pid(&self, unit: &str) -> String {
        fs::read_to_string(self.state(&format!("{unit}.pid")))
            .unwrap()
            .trim()
            .into()
    }

    fn assert_runs(&self, unit: &str, bin: &str) {
        let running = fs::metadata(format!("/proc/{}/exe", self.pid(unit))).unwrap();
        let installed = fs::metadata(self.fixture.home.join(".local/bin").join(bin)).unwrap();
        assert_eq!(
            (running.dev(), running.ino()),
            (installed.dev(), installed.ino()),
            "{unit}"
        );
    }

    fn sightings(&self) -> PathBuf {
        self.fixture
            .home
            .join(".local/state/plangraph/installed-not-live.json")
    }

    fn seen(&self) -> Vec<String> {
        let seen: std::collections::BTreeMap<String, u64> =
            serde_json::from_slice(&fs::read(self.sightings()).unwrap()).unwrap();
        seen.into_keys().collect()
    }
}

/// A release that ships the spawner unit, with the old daemon running hand-started.
fn releasing_host() -> Host {
    let mut host = Host::new();
    let fixture = &mut host.fixture;
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    let manifest = include_str!("../../../../deploy/manifest.toml");
    let (_, row) = manifest
        .split_once("\nname = \"pg-spawnd-serve\"\n")
        .expect("manifest ships the daemon unit");
    let row = row.split("\n[[").next().unwrap();
    fs::write(
        fixture.repo.join("deploy/manifest.toml"),
        format!(
            "[[unit]]\nname = \"pg-spawnd-serve\"\n{row}\n[[binary]]\npackage = \"pg-spawnd\"\nbin = \"pg-spawnd\"\nhosts = [\"all\"]\nfirst_run = \"fixture\"\n"
        ),
    )
    .unwrap();
    fs::write(
        fixture.repo.join("deploy/systemd").join(SPAWND),
        include_str!("../../../../deploy/systemd/pg-spawnd-serve.service"),
    )
    .unwrap();
    Fixture::git_at(&fixture.repo, &["add", "deploy"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "daemon unit",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(
        &fixture.temp.path().join("origin"),
        &["fetch", "../repo", "main:main"],
    );
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    write_executable(
        fixture.tools.join("cargo"),
        format!(
            r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
  printf '{{"packages":[{{"name":"pg-spawnd","metadata":{{"plangraph":{{"host-binaries":["pg-spawnd"]}}}},"targets":[{{"name":"pg-spawnd","kind":["bin"]}}]}}]}}\n'
else
  /usr/bin/mkdir -p "$CARGO_TARGET_DIR/release"
  /usr/bin/cp '{}' "$CARGO_TARGET_DIR/release/pg-spawnd"
fi
"#,
            host.daemon.display()
        ),
    );
    fixture.checks(Some("success"));
    host.install("pg-spawnd");
    host.start(SPAWND, "pg-spawnd");
    fs::remove_file(host.state(&format!("{SPAWND}.enabled"))).unwrap();
    fs::write(host.state(&format!("{SPAWND}.transient")), "").unwrap();
    host
}

/// A release replaces the hand-started daemon without a manual step and proves readiness.
#[test]
fn spawnd_host_unit_rollout_checks_ready() {
    let mut host = releasing_host();
    let output = host.fixture.run();
    assert!(output.status.success(), "{output:?}");
    let unit = host.fixture.home.join(".config/systemd/user").join(SPAWND);
    assert_eq!(
        fs::read_to_string(&unit).unwrap(),
        include_str!("../../../../deploy/systemd/pg-spawnd-serve.service")
    );
    assert!(host.children[0].try_wait().unwrap().is_some(), "old runs");
    assert!(host.fixture.home.join("runs-kept").exists());
    assert!(!unit
        .with_extension("service.d")
        .join("10-plangraph-handover.conf")
        .exists());
    host.assert_runs(SPAWND, "pg-spawnd");
    let log = String::from_utf8_lossy(&output.stdout);
    let receipt = format!("RELEASE UNIT {SPAWND} host=first version=pg-spawnd 0.1.0");
    assert!(log.contains(&receipt), "{log}");
}

/// A running daemon that cannot launch, or is another version, fails the run.
#[test]
fn spawnd_host_unit_rollout_rejects_an_unready_daemon() {
    for reply in [
        r#"{"status":"unready","version":"pg-spawnd 0.1.0","checks":{"codex":"missing"}}"#,
        r#"{"status":"ready","version":"pg-spawnd 0.0.9","checks":{}}"#,
    ] {
        let host = releasing_host();
        fs::write(host.fixture.home.join("ready-reply"), reply).unwrap();
        let output = host.fixture.run();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(errors.contains(SPAWND), "{errors}");
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(!log.contains("RELEASE UNIT"), "{log}");
    }
}

/// Idle services restart, a busy one is retried by a run that installs nothing, Keeper is only
/// reported, and a service left on a replaced file for an hour fails the run.
#[test]
fn host_sync_restarts_idle_services_on_replaced_files() {
    let mut host = Host::new();
    let home = host.fixture.home.clone();
    fs::write(
        host.fixture.repo.join("deploy/manifest.toml"),
        include_str!("../../../../deploy/manifest.toml"),
    )
    .unwrap();
    // Nothing is installed while the checks are pending.
    host.fixture.checks(None);
    let units = home.join(".config/systemd/user");
    fs::create_dir_all(&units).unwrap();
    for file in [SPAWND, KEEPER, "plangraph-state-shadow@.service"] {
        fs::write(units.join(file), "installed").unwrap();
    }
    host.install("plangraph");
    host.install("pg-spawnd");
    fs::write(home.join(format!("busy-{BUSY}")), "").unwrap();
    host.start(SPAWND, "pg-spawnd");
    host.start(KEEPER, "plangraph");
    host.start(IDLE, "plangraph");
    host.start(BUSY, "plangraph");
    host.start("unrelated.service", "plangraph");
    let work = home.join("work.pid");
    while fs::read_to_string(&work).map_or(true, |pid| pid.is_empty()) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let not_live = |output: &Output| -> Vec<String> {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix("installed, not live: "))
            .map(|line| line.split(' ').next().unwrap().to_owned())
            .collect()
    };

    let current = host.fixture.run();
    assert!(current.status.success(), "{current:?}");
    assert!(not_live(&current).is_empty(), "{current:?}");

    host.install("plangraph");
    host.install("pg-spawnd");
    let before: Vec<_> = [SPAWND, KEEPER, IDLE, BUSY, "unrelated.service"]
        .map(|unit| host.pid(unit))
        .into();
    let config = host.fixture.config.to_str().unwrap().to_owned();
    let preview = host
        .fixture
        .command(&["host-sync", "run", "--dry-run", &config]);
    let log = String::from_utf8_lossy(&preview.stdout);
    assert!(log.contains(&format!("PLAN restart {IDLE}")), "{log}");
    assert_eq!(host.pid(IDLE), before[2]);
    assert!(!host.sightings().exists());

    let first = host.fixture.run();
    assert!(first.status.success(), "{first:?}");
    assert_eq!(not_live(&first), [KEEPER, BUSY]);
    assert_eq!(host.seen(), [KEEPER, BUSY]);
    host.assert_runs(IDLE, "plangraph");
    host.assert_runs(SPAWND, "pg-spawnd");
    for (unit, index) in [(KEEPER, 1), (BUSY, 3), ("unrelated.service", 4)] {
        assert_eq!(host.pid(unit), before[index], "{unit} was restarted");
    }

    let pid = fs::read_to_string(&work).unwrap();
    assert!(Command::new("kill").arg(&pid).status().unwrap().success());
    fs::remove_file(home.join(format!("busy-{BUSY}"))).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let retried = host.fixture.run();
    assert!(retried.status.success(), "{retried:?}");
    assert_eq!(not_live(&retried), [KEEPER]);
    assert_eq!(host.seen(), [KEEPER]);
    host.assert_runs(BUSY, "plangraph");

    let hour_ago = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 3601;
    fs::write(host.sightings(), json!({ KEEPER: hour_ago }).to_string()).unwrap();
    let overdue = host.fixture.run();
    assert_eq!(overdue.status.code(), Some(1), "{overdue:?}");
    let errors = String::from_utf8_lossy(&overdue.stderr);
    assert!(errors.contains(KEEPER), "{errors}");
    assert_eq!(host.pid(KEEPER), before[1]);
}
