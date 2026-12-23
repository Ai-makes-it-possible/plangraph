//! A recording fake host: it answers by program name over a temporary file root.
#![allow(dead_code)]
mod disk;
pub use disk::{disk, mode};
use plangraph_cli::host_setup::{self, host::Download, Host};
use plangraph_cli::runner::steps::Step;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};

pub const IMAGE: &str = "/var/lib/plangraph-work.img";
pub const WORK: &str = "/mnt/plangraph-work";
pub const SAVED: &str = "/etc/plangraph/host-setup.toml";
pub const LOG: &str = "/var/log/plangraph/host-setup.log";
pub const DROP_IN: &str = "/etc/systemd/system/user-1000.slice.d/50-plangraph.conf";

#[derive(Default)]
pub struct Device {
    pub fstype: String,
    pub uuid: String,
    pub table: String,
    /// One line per device and child: its mount point.
    pub lines: Vec<String>,
}

pub struct Fake {
    pub dir: tempfile::TempDir,
    pub uid: u32,
    pub calls: Vec<String>,
    pub raw: Vec<String>,
    pub changes: Vec<String>,
    pub fail: Vec<String>,
    pub lines: Vec<String>,
    pub invoker: Option<String>,
    pub sudo_group: String,
    pub installed: BTreeSet<String>,
    pub linger: bool,
    pub loaded: BTreeMap<String, String>,
    pub timer_on: bool,
    pub mounts: BTreeMap<String, (String, String)>,
    pub loops: BTreeMap<String, String>,
    pub owners: BTreeMap<String, u32>,
    pub devices: BTreeMap<String, Device>,
    /// Answers of the next UUID reads; a read past the end returns nothing.
    pub uuids: Vec<String>,
    pub image_stat: String,
    pub image_type: String,
    /// The udev cache has not seen the new file system yet.
    pub stale_udev: bool,
}

impl Fake {
    pub fn new() -> Self {
        let fake = Fake {
            dir: tempfile::tempdir().unwrap(),
            uid: 0,
            calls: vec![],
            raw: vec![],
            changes: vec![],
            fail: vec![],
            lines: vec![],
            invoker: Some("owner".into()),
            sudo_group: "sudo:x:27:owner".into(),
            installed: BTreeSet::new(),
            linger: false,
            loaded: BTreeMap::new(),
            timer_on: false,
            mounts: BTreeMap::new(),
            loops: BTreeMap::new(),
            owners: BTreeMap::new(),
            devices: BTreeMap::new(),
            uuids: vec!["1111-aaaa".into()],
            image_stat: "regular file:0:600".into(),
            image_type: "ext4".into(),
            stale_udev: false,
        };
        fake.write("/proc/sys/kernel/osrelease", "6.8.0-generic\n");
        fake.write("/etc/fstab", "# table\n");
        std::fs::create_dir_all(fake.path("/var/lib")).unwrap();
        std::fs::create_dir_all(fake.path("/users/fleet")).unwrap();
        fake
    }

    pub fn wsl(self) -> Self {
        self.write(
            "/proc/sys/kernel/osrelease",
            "5.15.0-microsoft-standard-WSL2\n",
        );
        self
    }

    pub fn path(&self, logical: &str) -> PathBuf {
        self.dir.path().join(logical.trim_start_matches('/'))
    }

    pub fn write(&self, logical: &str, text: &str) {
        let path = self.path(logical);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn read(&self, logical: &str) -> String {
        std::fs::read_to_string(self.path(logical)).unwrap_or_default()
    }

    /// Every file below the root with its text.
    pub fn snapshot(&self) -> BTreeMap<PathBuf, String> {
        let mut found = BTreeMap::new();
        let mut folders = vec![self.dir.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let text = std::fs::read(&path).unwrap();
                    found.insert(path, String::from_utf8_lossy(&text).into_owned());
                }
            }
        }
        found
    }

    pub fn count(&self, needle: &str) -> usize {
        self.calls.iter().filter(|c| c.contains(needle)).count()
    }

    /// `host-setup VERB --host h1 --user fleet REST`, with `--yes` for apply.
    pub fn run(&mut self, verb: &str, rest: &[&str]) -> (i32, String) {
        let mut args = vec![verb, "--host", "h1", "--user", "fleet"];
        if verb == "apply" {
            args.push("--yes");
        }
        args.extend(rest);
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let mut out = Vec::new();
        let code = host_setup::run(&args, self, &mut out);
        (code, String::from_utf8(out).unwrap())
    }

    fn systemctl(&mut self, args: &[&str]) -> (i32, String) {
        let timer = "/etc/systemd/system/fstrim.timer.d/50-plangraph-wsl.conf";
        let service = "/etc/systemd/system/fstrim.service.d/50-plangraph-wsl.conf";
        let files = [
            ("user-1000.slice", DROP_IN),
            ("fstrim.timer", timer),
            ("fstrim.service", service),
        ];
        match args[0] {
            "daemon-reload" => {
                for (unit, file) in files {
                    self.loaded.insert(unit.into(), self.read(file));
                }
            }
            "enable" => {}
            "restart" => self.timer_on = true,
            "is-enabled" => return (0, "enabled".into()),
            "is-active" if self.timer_on => return (0, "active".into()),
            "is-active" => return (3, "inactive".into()),
            "show" => {
                let unit = args[1];
                let file = files.iter().find(|f| f.0 == unit).unwrap().1;
                let loaded = self.loaded.get(unit).cloned().unwrap_or_default();
                let stale = if loaded == self.read(file) {
                    "no"
                } else {
                    "yes"
                };
                let value = |key: &str| {
                    loaded
                        .lines()
                        .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                };
                let high = value("MemoryHigh").map_or("infinity".into(), |v| {
                    (v.trim_end_matches('G').parse::<u64>().unwrap() << 30).to_string()
                });
                return (
                    0,
                    format!(
                        "CPUWeight={}\nIOWeight={}\nMemoryHigh={high}\nNeedDaemonReload={stale}\n",
                        value("CPUWeight").unwrap_or("[not set]"),
                        value("IOWeight").unwrap_or("[not set]"),
                    ),
                );
            }
            other => panic!("systemctl {other}"),
        }
        (0, String::new())
    }

    fn answer(&mut self, argv: &[&str]) -> (i32, String) {
        let args = &argv[1..];
        let last = args.last().copied().unwrap_or("");
        match argv[0] {
            "id" => (0, "fleet".into()),
            "getent" if args[0] == "group" => (0, self.sudo_group.clone()),
            "getent" if last == "fleet" => (0, "fleet:x:1000:1000::/users/fleet:/bin/bash".into()),
            "getent" => (2, String::new()),
            "head" => match std::fs::read_to_string(self.path(last)) {
                Ok(text) => (0, text.lines().next().unwrap_or("").into()),
                Err(_) => (1, String::new()),
            },
            "cat" => match std::fs::read_to_string(self.path(last)) {
                Ok(text) => (0, text),
                Err(_) => (1, String::new()),
            },
            "readlink" => (0, last.into()),
            "test" => {
                let meta = std::fs::metadata(self.path(last));
                let ok = meta.is_ok_and(|m| args[0] == "-e" || m.len() > 0);
                (i32::from(!ok), String::new())
            }
            "sed" => {
                let text = self.read(last);
                self.write(last, &format!("umask 022\n{text}"));
                (0, String::new())
            }
            "cp" => {
                let text = self.read(args[0]);
                self.write(last, &text);
                (0, String::new())
            }
            "mkdir" => {
                for folder in args.iter().filter(|a| a.starts_with('/')) {
                    self.owners.insert(folder.to_string(), 1000);
                }
                (0, String::new())
            }
            "chown" => {
                self.owners.insert(last.into(), 1000);
                (0, String::new())
            }
            "dpkg-query" if self.installed.contains(last) => (0, "installed".into()),
            "dpkg-query" => (1, String::new()),
            "apt-get" => {
                if let Some(at) = args.iter().position(|a| *a == "install") {
                    let names = args[at + 1..].iter().filter(|a| !a.starts_with('-'));
                    self.installed.extend(names.map(|a| a.to_string()));
                }
                (0, String::new())
            }
            "loginctl" if args[0] == "enable-linger" => {
                self.linger = true;
                (0, String::new())
            }
            "loginctl" if self.linger => (0, "Linger=yes\n".into()),
            "loginctl" => (1, String::new()),
            "systemctl" => self.systemctl(args),
            "findmnt" => match self.mounts.get(last) {
                Some((source, _)) if args.contains(&"SOURCE") => (0, source.clone()),
                Some((_, uuid)) => (0, uuid.clone()),
                None => (1, String::new()),
            },
            "stat" if args[1] == "%d" => {
                let own = if self.mounts.contains_key(args[2]) {
                    2
                } else {
                    1
                };
                (0, format!("{own}\n1\n"))
            }
            "stat" if args[1] == "%F:%u:%a" => (0, self.image_stat.clone()),
            "stat" => {
                let found: Vec<_> = args[2..]
                    .iter()
                    .filter_map(|p| self.owners.get(*p))
                    .map(|uid| format!("{uid}:directory"))
                    .collect();
                (i32::from(found.len() != args.len() - 2), found.join("\n"))
            }
            "losetup" => (0, self.loops.get(last).cloned().unwrap_or_default()),
            "blkid" => self.blkid(args),
            "lsblk" => match self.devices.get(last) {
                Some(_) if args.contains(&"UUID") && self.stale_udev => (0, String::new()),
                Some(d) if args.contains(&"UUID") => (0, d.uuid.clone()),
                Some(d) => {
                    let rows = d.lines.iter();
                    let rows = rows.map(|m| format!("NAME=\"x\" MOUNTPOINT=\"{m}\"\n"));
                    (0, rows.collect())
                }
                None => (32, String::new()),
            },
            "df" => (0, "1G-blocks Avail\n 500 400\n".into()),
            "mkfs.ext4" => {
                if let Some(device) = self.devices.get_mut(last) {
                    device.fstype = "ext4".into();
                }
                (0, String::new())
            }
            "mount" => self.mount(last),
            "udevadm" => (0, String::new()),
            other => panic!("unexpected program {other}"),
        }
    }

    fn call(&mut self, program: &str, args: &[String]) -> (i32, String) {
        let mut argv: Vec<&str> = vec![program];
        argv.extend(args.iter().map(String::as_str));
        self.raw.push(argv.join(" "));
        if argv[0] == "runuser" {
            argv.drain(..4);
        }
        if argv[0] == "env" {
            argv.remove(0);
            while argv[0].contains('=') {
                argv.remove(0);
            }
        }
        let line = argv.join(" ");
        self.calls.push(line.clone());
        if self.fail.iter().any(|f| line.contains(f.as_str())) {
            return (1, String::new());
        }
        self.answer(&argv)
    }
}

impl Host for Fake {
    fn capture(&mut self, program: &str, args: &[String]) -> std::io::Result<Output> {
        let (code, text) = self.call(program, args);
        Ok(Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: text.into_bytes(),
            stderr: vec![],
        })
    }
    fn interactive(&mut self, program: &str, args: &[String]) -> std::io::Result<bool> {
        Ok(self.call(program, args).0 == 0)
    }
    fn apply(&mut self, step: &Step) -> Result<(), String> {
        let Step::Cmd { program, args, .. } = step else {
            panic!("only commands go through apply: {step:?}")
        };
        let (code, _) = self.call(program, args);
        self.changes.push(self.calls.last().unwrap().clone());
        (code == 0)
            .then_some(())
            .ok_or(format!("{program} exited {code}"))
    }
    fn read_line(&mut self) -> Option<String> {
        (!self.lines.is_empty()).then(|| self.lines.remove(0))
    }
    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn uid(&self) -> u32 {
        self.uid
    }
    fn invoker(&self) -> Option<String> {
        self.invoker.clone()
    }
    fn download(&mut self, _: &Download) -> Result<(), String> {
        panic!("no step of this slice downloads")
    }
}
