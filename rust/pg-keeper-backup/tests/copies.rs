//! The real command line copying a verified dump to two fake hosts over fake `ssh` and `scp`.

use pg_keeper_backup::names;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const COPIES: [&str; 2] = ["compact", "workstation"];

struct Fleet {
    tmp: tempfile::TempDir,
}

impl Fleet {
    /// A registry whose `code` host runs the backup and two hosts take its copies.
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let hosts: Vec<String> = ["code", "compact", "workstation"]
            .iter()
            .map(|id| {
                format!(
                    r#"{{"id":"{id}","aliases":[],"transport":"ssh","os":"linux","state_dir":"/srv/{id}",
"env":{{"PG_KEEPER_BACKUP_DIR":"{}"}},
"caps":{{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1}},
"warmup":{{"warmup_s":1,"ramp_mb":{{}}}},"session_mb":1,"roles":["implement"],"repos":{{}}}}"#,
                    tmp.path().join(id).display()
                )
            })
            .collect();
        let registry = format!(
            r#"{{"version":1,"self":"code","hosts":[{}]}}"#,
            hosts.join(",")
        );
        std::fs::write(tmp.path().join("hosts.json"), registry).unwrap();
        let bin = tmp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        for tool in ["ssh", "scp"] {
            std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_fake-docker"), bin.join(tool)).unwrap();
        }
        Self { tmp }
    }

    fn local(&self) -> PathBuf {
        self.tmp.path().join("backups")
    }

    fn host(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    fn run(&self, env: &[(&str, &str)]) -> Output {
        let path = format!(
            "{}:{}",
            self.tmp.path().join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        Command::new(env!("CARGO_BIN_EXE_pg-keeper-backup"))
            .args(["dump", "--verify", "--dir"])
            .arg(self.local())
            .arg("--hosts")
            .arg(self.tmp.path().join("hosts.json"))
            .args(["--docker", env!("CARGO_BIN_EXE_fake-docker")])
            .env("PATH", path)
            .env("PG_KEEPER_BACKUP_COPY_HOSTS", COPIES.join(" "))
            .env("FAKE_DOCKER_LOG", self.tmp.path().join("calls.log"))
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    fn ledger(&self) -> String {
        std::fs::read_to_string(self.local().join("keeper-schema-ledger.txt")).unwrap()
    }
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn files(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(dir).map_or_else(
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

fn dumps(dir: &Path) -> Vec<String> {
    files(dir)
        .into_iter()
        .filter(|name| names::parse(name).is_some())
        .collect()
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_verified_dump_appears_on_both_hosts_with_the_same_bytes() {
    let fleet = Fleet::new();
    let out = fleet.run(&[]);
    assert!(out.status.success(), "{}", text(&out));
    let [name] = dumps(&fleet.local()).try_into().unwrap();
    let want = std::fs::read(fleet.local().join(&name)).unwrap();
    for host in COPIES {
        assert_eq!(
            files(&fleet.host(host)),
            std::slice::from_ref(&name),
            "{host}"
        );
        assert_eq!(std::fs::read(fleet.host(host).join(&name)).unwrap(), want);
        assert_eq!(mode(&fleet.host(host).join(&name)), 0o600);
        assert_eq!(mode(&fleet.host(host)), 0o700);
    }
    assert_eq!(mode(&fleet.local()), 0o700);
    let line = fleet.ledger().lines().last().unwrap().to_owned();
    assert!(
        line.contains("copied=compact,workstation failed=- ") && line.ends_with(&name),
        "{line}"
    );
    // every checksum is read back before the plain name exists
    let calls = std::fs::read_to_string(fleet.tmp.path().join("calls.log")).unwrap();
    for host in COPIES {
        let of_host: Vec<_> = calls
            .lines()
            .filter(|l| l.starts_with(&format!("ssh {host} ")))
            .collect();
        let read = of_host.iter().position(|l| l.contains("sha256sum"));
        let renamed = of_host.iter().position(|l| l.contains("mv -f"));
        assert!(read.is_some() && read < renamed, "{of_host:?}");
    }
}

#[test]
fn a_host_that_is_away_is_named_and_the_other_gets_its_copy() {
    let fleet = Fleet::new();
    let out = fleet.run(&[("FAKE_SSH_AWAY", "compact")]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("compact: "), "{}", text(&out));
    assert!(dumps(&fleet.host("compact")).is_empty());
    assert_eq!(dumps(&fleet.host("workstation")), dumps(&fleet.local()));
    let ledger = fleet.ledger();
    assert!(
        ledger.contains("copied=workstation failed=compact "),
        "{ledger}"
    );
}

#[test]
fn a_broken_copy_never_gets_a_dump_name_and_removes_nothing_there() {
    let fleet = Fleet::new();
    let old: Vec<String> = (0..40)
        .map(|day| names::dump_name(19200, 1_700_000_000 + day * 86_400))
        .collect();
    std::fs::create_dir(fleet.host("compact")).unwrap();
    for name in &old {
        std::fs::write(fleet.host("compact").join(name), "old").unwrap();
    }
    let out = fleet.run(&[("FAKE_SCP_BROKEN", "compact")]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("checksum"), "{}", text(&out));
    assert_eq!(files(&fleet.host("compact")), old);
    assert_eq!(dumps(&fleet.host("workstation")).len(), 1);
    assert!(fleet.ledger().contains("failed=compact "));
}

#[test]
fn retention_on_a_host_runs_after_the_copy_and_leaves_other_names() {
    let fleet = Fleet::new();
    let host = fleet.host("compact");
    std::fs::create_dir(&host).unwrap();
    let old: Vec<String> = (0..120)
        .map(|day| names::dump_name(19200, 1_700_000_000 + day * 86_400))
        .collect();
    let others = ["notes.txt", "by-hand.dump", ".keeper-old.part"];
    for name in old.iter().map(String::as_str).chain(others) {
        std::fs::write(host.join(name), "old").unwrap();
    }
    let out = fleet.run(&[]);
    assert!(out.status.success(), "{}", text(&out));
    for name in others {
        assert!(host.join(name).exists(), "{name}");
    }
    let [new] = dumps(&fleet.local()).try_into().unwrap();
    let kept = dumps(&host);
    assert!(kept.contains(&new), "{kept:?}");
    // 14 days that lie in 4 weeks, then the newest dump of 4 weeks more
    assert_eq!(kept.len(), 18, "{kept:?}");
    assert!(!host.join(&old[0]).exists());
}

#[test]
fn an_unknown_host_or_one_without_a_folder_is_named_and_the_dump_stands() {
    let fleet = Fleet::new();
    let out = fleet.run(&[("PG_KEEPER_BACKUP_COPY_HOSTS", "nowhere,code workstation")]);
    assert!(out.status.success(), "{}", text(&out));
    let ledger = fleet.ledger();
    assert!(
        ledger.contains("copied=workstation failed=nowhere,code "),
        "{ledger}"
    );
    assert_eq!(dumps(&fleet.local()).len(), 1);
}
