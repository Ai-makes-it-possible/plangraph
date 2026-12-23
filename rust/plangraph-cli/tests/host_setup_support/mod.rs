//! A recording fake host: it answers by program name over a temporary file root and keeps
//! the state a real host would keep.
#![allow(dead_code)]
mod cases;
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
pub const TIMER: &str = "/etc/systemd/system/fstrim.timer.d/50-plangraph-wsl.conf";
pub const SERVICE: &str = "/etc/systemd/system/fstrim.service.d/50-plangraph-wsl.conf";
/// The fleet user's id in this fake.
pub const FLEET: u32 = 1000;

pub struct Fake {
    pub dir: tempfile::TempDir,
    pub uid: u32,
    pub calls: Vec<String>,
    pub raw: Vec<String>,
    pub changes: Vec<String>,
    pub fail: Vec<String>,
    pub invoker: Option<String>,
    pub sudo_group: String,
    pub accounts: Vec<String>,
    pub installed: BTreeSet<String>,
    pub linger: bool,
    pub loaded: BTreeMap<String, String>,
    pub timer_enabled: bool,
    pub timer_active: bool,
    /// A later drop-in or a runtime override that wins over ours.
    pub cpu_weight: Option<String>,
    pub calendar: Option<String>,
    pub mounts: BTreeMap<String, (String, String)>,
    pub loops: BTreeMap<String, String>,
    pub owners: BTreeMap<String, u32>,
    /// The UUID the next `mkfs` gives, and how often it can still be read.
    pub uuid: String,
    pub uuid_reads: usize,
    pub image_stat: String,
    pub image_type: String,
    pub free_bytes: u64,
    /// Calls that a signal ends before they answer.
    pub killed: Vec<String>,
    /// The device each `UUID=` of `fstab` stands for.
    pub devices: BTreeMap<String, String>,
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
            invoker: Some("owner".into()),
            sudo_group: "sudo:x:27:owner".into(),
            accounts: vec![
                "owner:x:999:999::/users/owner:/bin/bash".into(),
                "fleet:x:1000:1000::/users/fleet:/bin/bash".into(),
            ],
            installed: BTreeSet::new(),
            linger: false,
            loaded: BTreeMap::new(),
            timer_enabled: false,
            timer_active: false,
            cpu_weight: None,
            calendar: None,
            mounts: BTreeMap::new(),
            loops: BTreeMap::new(),
            owners: BTreeMap::new(),
            uuid: "1111-aaaa".into(),
            uuid_reads: usize::MAX,
            image_stat: "regular file:0:600".into(),
            image_type: "ext4".into(),
            free_bytes: 100 << 30,
            killed: vec![],
            devices: BTreeMap::new(),
        };
        fake.write("/proc/sys/kernel/osrelease", "6.8.0-generic\n");
        fake.write("/etc/fstab", "# table\n");
        for folder in ["/var/lib", "/users/fleet", "/mnt"] {
            std::fs::create_dir_all(fake.path(folder)).unwrap();
        }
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

    /// The real `chmod` below the fake root.
    pub fn change_mode(&self, change: &str, logical: &str) {
        let status = std::process::Command::new("chmod")
            .arg(change)
            .arg(self.path(logical))
            .status()
            .unwrap();
        assert!(status.success(), "chmod {change} {logical}");
    }

    /// Every file below the root with its text. Not for a root that holds the sparse image.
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

    /// The log lines that report a step's result, without the undo lines.
    pub fn results(&self) -> Vec<String> {
        let log = self.read(LOG);
        let lines = log.lines().filter(|l| l.split(' ').nth(2) != Some("undo"));
        lines.map(String::from).collect()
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
        let files = [
            ("user-1000.slice", DROP_IN),
            ("fstrim.timer", TIMER),
            ("fstrim.service", SERVICE),
        ];
        match args[0] {
            "daemon-reload" => {
                for (unit, file) in files {
                    self.loaded.insert(unit.into(), self.read(file));
                }
            }
            "enable" => self.timer_enabled = true,
            "restart" => self.timer_active = true,
            "is-enabled" if self.timer_enabled => return (0, "enabled".into()),
            "is-enabled" => return (1, "disabled".into()),
            "is-active" if self.timer_active => return (0, "active".into()),
            "is-active" => return (3, "inactive".into()),
            "show" => {
                let unit = args[1];
                let asked: Vec<&str> = args
                    .windows(2)
                    .filter(|pair| pair[0] == "-p")
                    .map(|pair| pair[1])
                    .collect();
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
                let calendar = self.calendar.clone().unwrap_or_else(|| {
                    let daily = loaded.contains("OnCalendar=daily");
                    let day = if daily { "" } else { "Mon " };
                    format!("{day}*-*-* 00:00:00")
                });
                let shown = format!(
                    "CPUWeight={}\nIOWeight={}\nMemoryHigh={high}\nNeedDaemonReload={stale}\n\
                     TimersCalendar={{ OnCalendar={calendar} ; next_elapse=n/a }}\n",
                    self.cpu_weight
                        .as_deref()
                        .or(value("CPUWeight"))
                        .unwrap_or("[not set]"),
                    value("IOWeight").unwrap_or("[not set]"),
                );
                let shown = shown
                    .lines()
                    .filter(|l| asked.iter().any(|p| l.starts_with(p)));
                return (0, shown.collect::<Vec<_>>().join("\n"));
            }
            other => panic!("systemctl {other}"),
        }
        (0, String::new())
    }

    fn answer(&mut self, argv: &[&str], caller: u32) -> (i32, String) {
        let args = &argv[1..];
        let last = args.last().copied().unwrap_or("");
        match argv[0] {
            "id" => (0, "fleet".into()),
            "getent" if args[0] == "group" => (0, self.sudo_group.clone()),
            "getent" if args.len() == 1 => (0, self.accounts.join("\n")),
            "getent" => {
                let prefix = format!("{last}:");
                match self.accounts.iter().find(|a| a.starts_with(&prefix)) {
                    Some(line) => (0, line.clone()),
                    None => (2, String::new()),
                }
            }
            "head" => match std::fs::read_to_string(self.path(last)) {
                Ok(text) => (0, text.split('\n').next().unwrap_or("").into()),
                Err(_) => (1, String::new()),
            },
            "cat" => match std::fs::read_to_string(self.path(last)) {
                Ok(text) => (0, text),
                Err(_) => (1, String::new()),
            },
            "readlink" => (0, last.into()),
            "sed" => {
                let status = std::process::Command::new("sed")
                    .args(&args[..args.len() - 1])
                    .arg(self.path(last))
                    .status()
                    .unwrap();
                (status.code().unwrap(), String::new())
            }
            "chmod" => {
                self.change_mode(args[0], last);
                (0, String::new())
            }
            "cp" => {
                let text = self.read(args[0]);
                self.write(last, &text);
                (0, String::new())
            }
            "mkdir" => {
                // Without `-m` the caller's own umask decides; a strict one gives 0700.
                let mode = args.windows(2).find(|pair| pair[0] == "-m");
                for folder in args.iter().filter(|a| a.starts_with('/')) {
                    if std::fs::create_dir(self.path(folder)).is_err() {
                        return (1, String::new());
                    }
                    self.change_mode(mode.map_or("700", |pair| pair[1]), folder);
                    self.owners.insert(folder.to_string(), caller);
                }
                (0, String::new())
            }
            "test" => {
                assert_eq!(args[0], "-w");
                let owner = self.owners.get(last).copied().unwrap_or(0);
                (i32::from(caller != 0 && owner != caller), String::new())
            }
            "stat" if args[1] == "%u" => {
                let owner = self.owners.get(last).copied().unwrap_or(0);
                (i32::from(!self.path(last).exists()), owner.to_string())
            }
            "stat" => (0, self.image_stat.clone()),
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
            "findmnt" | "losetup" | "blkid" | "df" | "mkfs.ext4" | "mount" => self.disk(argv),
            other => panic!("unexpected program {other}"),
        }
    }

    fn call(&mut self, program: &str, args: &[String]) -> (i32, String) {
        let mut argv: Vec<&str> = vec![program];
        argv.extend(args.iter().map(String::as_str));
        self.raw.push(argv.join(" "));
        let mut caller = self.uid;
        if argv[0] == "runuser" {
            argv.drain(..4);
            caller = FLEET;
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
        self.answer(&argv, caller)
    }
}

impl Host for Fake {
    fn capture(&mut self, program: &str, args: &[String]) -> std::io::Result<Output> {
        let (code, text) = self.call(program, args);
        let line = self.calls.last().unwrap();
        let killed = self.killed.iter().any(|k| line.contains(k.as_str()));
        Ok(Output {
            status: ExitStatus::from_raw(if killed { 9 } else { code << 8 }),
            stdout: if killed { vec![] } else { text.into_bytes() },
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
        None
    }
    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn mount_points(&self) -> std::io::Result<Vec<PathBuf>> {
        Ok(self.mounts.keys().map(|target| self.path(target)).collect())
    }
    fn identity(&self, path: &Path) -> std::io::Result<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        let inode = std::fs::symlink_metadata(path)?.ino();
        let mounted = self.mounts.keys().any(|t| path.starts_with(self.path(t)));
        Ok((if mounted { 2 } else { 1 }, inode))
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
