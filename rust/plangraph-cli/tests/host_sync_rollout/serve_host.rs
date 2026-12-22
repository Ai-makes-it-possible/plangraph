//! A host whose fake user manager runs what the loaded unit definitions say.
use super::super::*;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

/// A real executable, so `/proc/<pid>/exe` names the file the manager started. A `seat-<unit>`
/// run is no child of the daemon, as in its own scope; a `busy-<unit>` one is the daemon's work.
const DAEMON: &str = r##"
use std::{env, fs, io::Write, process::{exit, Command}, thread, time::{Duration, Instant}};
extern "C" { fn prctl(option: i32, a: u64, b: u64, c: u64, d: u64) -> i32; }
fn main() {
    let home = env::var("HOME").unwrap_or_default();
    let flag = |name: &str| fs::metadata(format!("{home}/{name}")).is_ok();
    match env::args().nth(1).as_deref() {
        Some("--version") => println!("pg-spawnd 0.1.0"),
        Some("serve") => {
            let unit = env::var("UNIT").unwrap_or_default();
            if flag(&format!("undumpable-{unit}")) {
                unsafe { prctl(4, 0, 0, 0, 0) };
            }
            if flag(&format!("seat-{unit}")) {
                let started = Command::new("/bin/sh")
                    .args(["-c", "/usr/bin/sleep 300 >/dev/null 2>&1 & echo $!"])
                    .output()
                    .unwrap();
                let group = format!("{home}/units/{unit}.cgroup");
                let mut group = fs::OpenOptions::new().create(true).append(true).open(group).unwrap();
                group.write_all(&started.stdout).unwrap();
            }
            let end = Instant::now() + Duration::from_secs(300);
            let (mut work, mut up) = (None, false);
            while Instant::now() < end {
                if work.is_none() && flag(&format!("busy-{unit}")) {
                    let child = Command::new("/usr/bin/sleep").arg("300").spawn().unwrap();
                    fs::write(format!("{home}/work-{unit}"), child.id().to_string()).unwrap();
                    work = Some(child);
                }
                if work.as_mut().is_some_and(|child| child.try_wait().unwrap().is_some()) {
                    work = None;
                }
                if !up {
                    fs::write(format!("{home}/up-{unit}"), "").unwrap();
                    up = true;
                }
                thread::sleep(Duration::from_millis(20));
            }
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

/// Definitions are read from `$HOME/loaded`, which only `daemon-reload` refreshes. A unit with a
/// file under `run/transient` is transient, whatever is installed under its name.
const SYSTEMCTL: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/commands"
units="$HOME/units"
transient="$HOME/run/transient"
config="$HOME/.config/systemd/user"
loaded="$HOME/loaded"
alive() {
  [ -f "$units/$1.pid" ] || return 1
  read -r number < "$units/$1.pid"
  [ -f "/proc/$number/stat" ] || return 1
  read -r _ _ state _ < "/proc/$number/stat"
  [ "$state" != Z ]
}
case "$*" in
  *list-units*--state=running*)
    for file in "$units"/*.pid; do
      name=${file##*/}; name=${name%.pid}
      if alive "$name"; then echo "$name loaded active running fixture"; fi
    done
    exit 0 ;;
esac
verb=$2
unit=
path=
for arg in "$@"; do case "$arg" in *.service) unit=${arg##*/}; path=$arg ;; esac; done
if [ "$verb" = daemon-reload ]; then
  /usr/bin/rm -rf "$loaded"
  /usr/bin/mkdir -p "$loaded/config" "$loaded/transient"
  if [ -d "$config" ]; then /usr/bin/cp -r "$config/." "$loaded/config/"; fi
  /usr/bin/cp -r "$transient/." "$loaded/transient/"
  exit 0
fi
[ -n "$unit" ] || exit 0
setting() {
  value=
  template=$unit
  case "$unit" in *@*.service) template="${unit%%@*}@.service" ;; esac
  fragment="$loaded/transient/$unit"
  [ -f "$fragment" ] || fragment="$loaded/config/$unit"
  [ -f "$fragment" ] || fragment="$loaded/config/$template"
  for file in "$fragment" "$loaded/config/$unit.d"/*.conf; do
    [ -f "$file" ] || continue
    while IFS= read -r line || [ -n "$line" ]; do
      case "$line" in "$1="*) value=${line#*=} ;; esac
    done < "$file"
  done
  echo "$value"
}
boot() {
  command=$(setting ExecStart)
  program=${command%% *}
  case "$program" in %h*) program=$HOME${program#??} ;; esac
  [ -x "$program" ] || exit 1
  /usr/bin/rm -f "$HOME/up-$unit"
  UNIT=$unit "$program" ${command#* } </dev/null >/dev/null 2>&1 &
  echo $! > "$units/$unit.pid"
}
halt() {
  if alive "$unit"; then
    kill "$number"
    tries=0
    while alive "$unit" && [ $tries -lt 500 ]; do /usr/bin/sleep 0.01; tries=$((tries + 1)); done
  fi
  if [ "$(setting KillMode)" != process ] && [ -f "$units/$unit.cgroup" ]; then
    while read -r member; do kill "$member"; done < "$units/$unit.cgroup"
  fi
  /usr/bin/rm -f "$units/$unit.pid"
}
link="$config/default.target.wants/$unit"
case "$verb" in
  show)
    if [ -f "$transient/$unit" ]; then
      echo Transient=yes; echo "FragmentPath=$transient/$unit"
    else
      echo Transient=no; echo "FragmentPath=$config/$unit"
    fi
    echo DropInPaths=
    if alive "$unit"; then echo "MainPID=$number"; else echo MainPID=0; fi ;;
  stop) halt; /usr/bin/rm -f "$transient/$unit" "$loaded/transient/$unit" ;;
  restart)
    halt; boot
    if [ -f "$HOME/after-restart-$unit" ]; then
      read -r other < "$HOME/after-restart-$unit"
      : > "$HOME/busy-$other"
      tries=0
      while [ ! -s "$HOME/work-$other" ] && [ $tries -lt 500 ]; do /usr/bin/sleep 0.01; tries=$((tries + 1)); done
    fi ;;
  start)
    alive "$unit" && exit 0
    if [ ! -f "$transient/$unit" ]; then
      if [ -e "$HOME/kill-at-start" ]; then /usr/bin/rm "$HOME/kill-at-start"; kill -9 $PPID; exit 1; fi
      [ -e "$HOME/fail-start" ] && exit 1
    fi
    boot ;;
  enable)
    case "$path" in
      /*) ;;
      *) [ -f "$transient/$unit" ] && exit 1; path="$config/$unit" ;;
    esac
    /usr/bin/mkdir -p "$config/default.target.wants"
    /usr/bin/ln -sfn "$path" "$link" ;;
  disable) /usr/bin/rm -f "$link" ;;
  is-enabled)
    if [ -f "$transient/$unit" ]; then echo transient; exit 1
    elif [ -e "$units/$unit.runtime" ]; then echo enabled-runtime
    elif [ -L "$link" ]; then echo enabled
    else echo disabled; exit 1; fi ;;
  is-active) if alive "$unit"; then echo active; else echo inactive; exit 3; fi ;;
esac
exit 0
"#;

/// A host with the fake manager; every process it still runs dies with the test.
pub(super) struct Host {
    pub(super) fixture: Fixture,
    pub(super) daemon: PathBuf,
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
        Self { fixture, daemon }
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
