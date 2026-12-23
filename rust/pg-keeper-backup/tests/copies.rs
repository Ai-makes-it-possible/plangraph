//! The real command line copying a verified dump to two fake hosts over fake `ssh` and `scp`.

use pg_keeper_backup::{copy, names};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

const COPIES: [&str; 2] = ["compact", "workstation"];
/// What the systemd unit passes, `--dir` apart.
const UNIT: [&str; 3] = ["dump", "--verify", "--copy"];

struct Fleet {
    tmp: tempfile::TempDir,
}

impl Fleet {
    /// A registry whose `code` host runs the backup and two hosts take its copies.
    fn new() -> Self {
        let fleet = Self {
            tmp: tempfile::tempdir().unwrap(),
        };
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
    fn registry(&self, hosts: &[(&str, String)]) {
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

    fn local(&self) -> PathBuf {
        self.tmp.path().join("backups")
    }

    fn host(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let path = format!(
            "{}:{}",
            self.tmp.path().join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        Command::new(env!("CARGO_BIN_EXE_pg-keeper-backup"))
            .args(args)
            .arg("--dir")
            .arg(self.local())
            .arg("--hosts")
            .arg(self.tmp.path().join("hosts.json"))
            .args(["--docker", env!("CARGO_BIN_EXE_fake-docker")])
            .env("PATH", path)
            .env("FAKE_DOCKER_LOG", self.tmp.path().join("calls.log"))
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    fn run(&self, env: &[(&str, &str)]) -> Output {
        self.run_with(&UNIT, env)
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.tmp.path().join("calls.log")).unwrap()
    }

    fn ledger(&self) -> String {
        fs::read_to_string(self.local().join("keeper-schema-ledger.txt")).unwrap()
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

fn dumps(dir: &Path) -> Vec<String> {
    files(dir)
        .into_iter()
        .filter(|name| names::parse(name).is_some())
        .collect()
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// One dump name per day for `days` days, all long past.
fn old_dumps(days: u64) -> Vec<String> {
    (0..days)
        .map(|day| names::dump_name(19200, 1_700_000_000 + day * 86_400))
        .collect()
}

fn seed<'a>(dir: &Path, names: impl IntoIterator<Item = &'a str>) {
    fs::create_dir_all(dir).unwrap();
    for name in names {
        fs::write(dir.join(name), "old").unwrap();
    }
}

#[test]
fn a_verified_dump_appears_on_both_hosts_with_the_same_bytes() {
    let fleet = Fleet::new();
    let out = fleet.run(&[]);
    assert!(out.status.success(), "{}", text(&out));
    let [name] = dumps(&fleet.local()).try_into().unwrap();
    let want = fs::read(fleet.local().join(&name)).unwrap();
    for host in COPIES {
        assert_eq!(
            files(&fleet.host(host)),
            std::slice::from_ref(&name),
            "{host}"
        );
        assert_eq!(fs::read(fleet.host(host).join(&name)).unwrap(), want);
        assert_eq!(mode(&fleet.host(host).join(&name)), 0o600);
        assert_eq!(mode(&fleet.host(host)), 0o700);
    }
    // the backup's own host takes no copy
    assert!(!fleet.host("code").exists());
    assert_eq!(mode(&fleet.local()), 0o700);
    let line = fleet.ledger().lines().last().unwrap().to_owned();
    assert!(
        line.contains("copied=compact,workstation failed=- ") && line.ends_with(&name),
        "{line}"
    );
    // every checksum is read back before the plain name exists
    let calls = fleet.calls();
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
fn only_a_verified_dump_of_a_run_that_asks_for_copies_reaches_another_host() {
    for args in [&["dump", "--verify"][..], &["dump", "--copy"][..]] {
        let fleet = Fleet::new();
        let out = fleet.run_with(args, &[]);
        assert!(out.status.success(), "{}", text(&out));
        let calls = fleet.calls();
        assert!(
            !calls
                .lines()
                .any(|l| l.starts_with("ssh ") || l.starts_with("scp ")),
            "{args:?}: {calls}"
        );
        assert!(COPIES.iter().all(|host| !fleet.host(host).exists()));
        assert_eq!(fleet.ledger().lines().count(), 1, "{args:?}");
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
    let old = old_dumps(40);
    seed(&fleet.host("compact"), old.iter().map(String::as_str));
    let out = fleet.run(&[("FAKE_SCP_BROKEN", "compact")]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("checksum"), "{}", text(&out));
    assert_eq!(files(&fleet.host("compact")), old);
    assert_eq!(dumps(&fleet.host("workstation")).len(), 1);
    assert!(fleet.ledger().contains("failed=compact "));
}

#[test]
fn retention_on_a_host_counts_regular_files_only_and_leaves_other_names() {
    let fleet = Fleet::new();
    let host = fleet.host("compact");
    let old = old_dumps(120);
    let others = ["notes.txt", "by-hand.dump", ".keeper-old.part"];
    seed(&host, old.iter().map(String::as_str).chain(others));
    // newer than every file, and neither is a dump
    let folder = names::dump_name(19200, 1_700_000_000 + 130 * 86_400);
    let link = names::dump_name(19200, 1_700_000_000 + 140 * 86_400);
    fs::create_dir(host.join(&folder)).unwrap();
    std::os::unix::fs::symlink(host.join("notes.txt"), host.join(&link)).unwrap();
    let out = fleet.run(&[]);
    assert!(out.status.success(), "{}", text(&out));
    for name in others.into_iter().chain([folder.as_str(), link.as_str()]) {
        assert!(host.join(name).exists(), "{name}");
    }
    let [new] = dumps(&fleet.local()).try_into().unwrap();
    let kept: Vec<String> = dumps(&host)
        .into_iter()
        .filter(|name| *name != folder && *name != link)
        .collect();
    assert!(kept.contains(&new), "{kept:?}");
    // 14 days that lie in 4 weeks, then the newest dump of 4 weeks more
    assert_eq!(kept.len(), 18, "{kept:?}");
    assert!(!host.join(&old[0]).exists());
}

#[test]
fn old_temporary_files_of_an_interrupted_copy_go_before_the_next_one() {
    let fleet = Fleet::new();
    let host = fleet.host("compact");
    let dump = names::dump_name(19200, 1_700_000_000);
    let stale = format!(".{dump}.1.part");
    let fresh = format!(".{dump}.2.part");
    let other = ".other.part";
    seed(&host, [stale.as_str(), fresh.as_str(), other]);
    let two_days_ago = SystemTime::now() - Duration::from_secs(2 * 86_400);
    for name in [stale.as_str(), other] {
        let file = fs::File::options()
            .write(true)
            .open(host.join(name))
            .unwrap();
        file.set_modified(two_days_ago).unwrap();
    }
    // the transfer fails: what is left shows what the run removed before it
    let out = fleet.run(&[("FAKE_SCP_BROKEN", "compact")]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(files(&host), [fresh.as_str(), other]);
}

#[test]
fn a_pruning_error_stops_no_copy_and_no_pruning_on_the_hosts() {
    let fleet = Fleet::new();
    let old = old_dumps(120);
    seed(&fleet.local(), old.iter().map(String::as_str));
    seed(&fleet.host("compact"), old.iter().map(String::as_str));
    // the ledger exists, so that lines can still be added once the folder is sealed
    fs::write(fleet.local().join("keeper-schema-ledger.txt"), "").unwrap();
    let open = fs::metadata(fleet.local()).unwrap().permissions();
    let out = fleet.run(&[("FAKE_SCP_THEN", "seal")]);
    fs::set_permissions(fleet.local(), open).unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("pruning "), "{}", text(&out));
    for host in COPIES {
        assert!(!dumps(&fleet.host(host)).is_empty(), "{host}");
    }
    assert!(!fleet.host("compact").join(&old[0]).exists());
    assert!(fleet.local().join(&old[0]).exists());
}

#[test]
fn a_copy_line_that_cannot_be_written_ends_the_command_with_an_error() {
    let fleet = Fleet::new();
    let out = fleet.run(&[("FAKE_SCP_THEN", "block-ledger")]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("ledger:"), "{}", text(&out));
}

#[test]
fn only_a_host_with_a_dump_folder_is_a_copy_host_and_a_bad_folder_is_named() {
    let fleet = Fleet::new();
    let dir = fleet.host("workstation").display().to_string();
    fleet.registry(&[
        ("code", "{}".to_owned()),
        ("compact", "{}".to_owned()),
        ("relative", r#"{"PG_KEEPER_BACKUP_DIR":"dumps"}"#.to_owned()),
        (
            "workstation",
            format!(r#"{{"PG_KEEPER_BACKUP_DIR":"{dir}"}}"#),
        ),
    ]);
    let out = fleet.run(&[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!fleet.calls().contains("ssh compact"));
    let ledger = fleet.ledger();
    assert!(
        ledger.contains("copied=workstation failed=relative "),
        "{ledger}"
    );
}

#[test]
fn a_registry_that_cannot_be_read_is_recorded_and_the_dump_stands() {
    let fleet = Fleet::new();
    fs::remove_file(fleet.tmp.path().join("hosts.json")).unwrap();
    let out = fleet.run(&[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("hosts registry"), "{}", text(&out));
    assert!(fleet.ledger().contains("copied=- failed=* "));
    assert_eq!(dumps(&fleet.local()).len(), 1);
}

#[test]
fn the_listing_tells_a_missing_folder_from_one_that_cannot_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let list = |dir: &Path| {
        let out = Command::new("sh")
            .args(["-c", &copy::list_command(dir.to_str().unwrap())])
            .output()
            .unwrap();
        copy::listed(out.status.code(), &String::from_utf8_lossy(&out.stdout))
    };
    let dir = tmp.path().join("dumps");
    assert_eq!(list(&dir), Some(Vec::new()));
    assert_eq!(list(&dir.join("deeper")), Some(Vec::new()));
    seed(&dir, ["a.dump"]);
    fs::create_dir(dir.join("b.dump")).unwrap();
    std::os::unix::fs::symlink(dir.join("a.dump"), dir.join("c.dump")).unwrap();
    assert_eq!(list(&dir), Some(vec!["a.dump".to_owned()]));
    // a file where the folder should be
    assert_eq!(list(&dir.join("a.dump")), None);
    let shut = tmp.path().join("shut");
    fs::create_dir(&shut).unwrap();
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
    // root reads everything, so there is nothing to tell apart there
    if fs::read_dir(&shut).is_err() {
        assert_eq!(list(&shut), None);
        assert_eq!(list(&shut.join("dumps")), None);
    }
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o600)).unwrap();
}
