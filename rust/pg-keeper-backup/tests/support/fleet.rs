//! A fake fleet for the command line: the backup folder, a hosts registry, and `ssh` and
//! `scp` stand-ins with one folder per host.

use pg_keeper_backup::names;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// What the systemd unit passes, `--dir` apart.
pub const UNIT: [&str; 3] = ["dump", "--verify", "--copy"];

pub struct Fleet {
    pub tmp: tempfile::TempDir,
    /// The backup folder.
    pub local: PathBuf,
}

impl Fleet {
    /// A registry whose `code` host runs the backup and two hosts take its copies.
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("backups");
        let fleet = Self { tmp, local };
        let folders = ["code", "compact", "workstation"].map(|id| {
            let dir = fleet.host(id).display().to_string();
            (id, format!(r#"{{"PG_KEEPER_BACKUP_DIR":"{dir}"}}"#))
        });
        fleet.registry(&folders);
        let bin = fleet.tmp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        for tool in ["ssh", "scp"] {
            std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_fake-docker"), bin.join(tool)).unwrap();
        }
        fleet
    }

    /// Write the registry with these hosts and their `env` values.
    pub fn registry(&self, hosts: &[(&str, String)]) {
        let hosts: Vec<String> = hosts
            .iter()
            .map(|(id, env)| {
                format!(
                    r#"{{"id":"{id}","aliases":[],"transport":"ssh","os":"linux","state_dir":"/srv/{id}",
"env":{env},"caps":{{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1}},
"warmup":{{"warmup_s":1,"ramp_mb":{{}}}},"session_mb":1,"roles":["implement"],"repos":{{}}}}"#
                )
            })
            .collect();
        let registry = format!(
            r#"{{"version":1,"self":"code","hosts":[{}]}}"#,
            hosts.join(",")
        );
        fs::write(self.tmp.path().join("hosts.json"), registry).unwrap();
    }

    pub fn host(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    pub fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        self.run_in(&self.local, args, env)
    }

    /// [`Fleet::run_with`] with another backup folder.
    pub fn run_in(&self, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
        let path = format!(
            "{}:{}",
            self.tmp.path().join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        Command::new(env!("CARGO_BIN_EXE_pg-keeper-backup"))
            .args(args)
            .arg("--dir")
            .arg(dir)
            .arg("--hosts")
            .arg(self.tmp.path().join("hosts.json"))
            .args(["--docker", env!("CARGO_BIN_EXE_fake-docker")])
            .env("PATH", path)
            .env("FAKE_DOCKER_LOG", self.tmp.path().join("calls.log"))
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    pub fn ledger(&self) -> String {
        fs::read_to_string(self.local.join("keeper-schema-ledger.txt")).unwrap()
    }
}

pub fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

pub fn files(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |entries| {
            entries
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        },
    );
    all.sort();
    all
}

pub fn dumps(dir: &Path) -> Vec<String> {
    files(dir)
        .into_iter()
        .filter(|name| names::parse(name).is_some())
        .collect()
}

pub fn seed<'a>(dir: &Path, names: impl IntoIterator<Item = &'a str>, content: &str) {
    fs::create_dir_all(dir).unwrap();
    for name in names {
        fs::write(dir.join(name), content).unwrap();
    }
}
