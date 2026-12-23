use super::{evaluate, Context, Observation};
use crate::oversight::{
    config::{Config, BUILTIN},
    probe_fake::FakeProbe,
};
use pg_keeper_backup::names;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const NOW: i64 = 1_794_000_000;
const HOUR: i64 = 3_600;
const COPIES: [&str; 2] = ["compact", "workstation"];

/// A keeper host whose two copy hosts are the other entries of the example registry.
struct World {
    home: tempfile::TempDir,
    probe: FakeProbe,
}

fn listing(host: &str) -> String {
    format!("ssh -o BatchMode=yes -o ConnectTimeout=5 -- {host} ls -1A -- /srv/{host}/dumps")
}

impl World {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let mut registry: Value = serde_json::from_str(include_str!(
            "../../../../../docs/schemas/examples/hosts.example.json"
        ))
        .unwrap();
        for host in registry["hosts"].as_array_mut().unwrap() {
            let id = host["id"].as_str().unwrap().to_owned();
            host["os"] = json!("linux");
            host["state_dir"] = json!(format!("/srv/{id}"));
            host["repos"] = json!({});
            host.as_object_mut().unwrap().remove("wsl_distro");
            host.as_object_mut().unwrap().remove("ssh_target");
            host["env"] = json!({"PG_KEEPER_BACKUP_DIR": format!("/srv/{id}/dumps")});
        }
        registry["public_repos"] = json!([]);
        let config = home.path().join(".config/plangraph");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
        let mut world = Self {
            home,
            probe: FakeProbe::default(),
        };
        world.file(
            ".config/plangraph/keeper-backup.env",
            "PGPASSWORD=fixture\nPG_KEEPER_BACKUP_COPY_HOSTS=\"compact workstation\"\n",
        );
        world
    }

    fn file(&mut self, path: &str, data: &str) {
        let path = self.home.path().join(path);
        self.probe.file(path, 1, NOW, data);
    }

    /// The keeper host's folder and ledger hold one verified dump of this age.
    fn local(&mut self, age: i64) {
        let at = (NOW - age) as u64;
        let name = names::dump_name(19200, at);
        self.file(&format!(".local/share/plangraph/backups/{name}"), "dump");
        self.file(
            ".local/share/plangraph/backups/keeper-schema-ledger.txt",
            &format!(
                "{} seq=19200 size=4 sha256=0 verified=yes file={name}\n",
                names::stamp(at)
            ),
        );
    }

    fn remote(&mut self, host: &str, age: i64) {
        let name = names::dump_name(19200, (NOW - age) as u64);
        self.probe
            .commands
            .insert(listing(host), (0, format!("notes.txt\n{name}\n")));
    }

    fn away(&mut self, host: &str) {
        self.probe
            .commands
            .insert(listing(host), (255, String::new()));
    }

    fn all(&mut self, age: i64) {
        self.local(age);
        for host in COPIES {
            self.remote(host, age);
        }
    }

    fn check(&self, prior: Value, now: i64) -> Observation {
        let config = Config::parse(BUILTIN).unwrap();
        let check = config
            .check
            .iter()
            .find(|row| row.id == "keeper.backup")
            .unwrap();
        evaluate(&Context {
            check,
            config: &config,
            probe: &self.probe,
            env: &BTreeMap::new(),
            home: self.home.path() as &Path,
            host: "code",
            roles: &BTreeSet::from(["keeper".into()]),
            prior,
            now,
            heartbeat_age: None,
        })
        .unwrap()
    }
}

fn subjects(seen: &Observation) -> Vec<&str> {
    seen.signals.iter().map(|s| s.subject.as_str()).collect()
}

#[test]
fn a_dump_of_25_hours_is_quiet_and_one_of_26_hours_and_a_minute_alarms_on_each_host() {
    let mut world = World::new();
    world.all(25 * HOUR);
    let quiet = world.check(Value::Null, NOW);
    assert!(
        subjects(&quiet).is_empty() && quiet.complete,
        "{:?}",
        quiet.signals
    );
    world.probe.files.clear();
    world.file(
        ".config/plangraph/keeper-backup.env",
        "PG_KEEPER_BACKUP_COPY_HOSTS=compact,workstation\n",
    );
    world.all(26 * HOUR + 60);
    let late = world.check(Value::Null, NOW);
    assert_eq!(subjects(&late), ["keeper-host", "compact", "workstation"]);
    assert!(
        late.signals[1].summary.contains("26h"),
        "{:?}",
        late.signals
    );
}

#[test]
fn a_host_that_cannot_be_read_alarms_only_after_26_hours_and_stays_until_read() {
    let mut world = World::new();
    world.all(HOUR);
    let first = world.check(Value::Null, NOW);
    world.away("compact");
    world.all_but_compact(25 * HOUR);
    let soon = world.check(first.data, NOW + 25 * HOUR);
    assert!(subjects(&soon).is_empty(), "{:?}", soon.signals);
    world.all_but_compact(26 * HOUR + 60);
    let late = world.check(soon.data, NOW + 26 * HOUR + 60);
    assert_eq!(subjects(&late), ["compact"]);
    assert!(late.signals[0].summary.contains("cannot be read"));
    world.all_but_compact(27 * HOUR);
    world.remote("compact", -27 * HOUR);
    let back = world.check(late.data, NOW + 27 * HOUR);
    assert!(subjects(&back).is_empty(), "{:?}", back.signals);
}

impl World {
    /// The other two hosts got a fresh dump at `NOW + since`.
    fn all_but_compact(&mut self, since: i64) {
        self.local(-since);
        self.remote("workstation", -since);
    }
}

#[test]
fn an_empty_folder_and_an_old_restore_test_alarm() {
    let mut world = World::new();
    world.all(HOUR);
    world
        .probe
        .commands
        .insert(listing("compact"), (0, String::new()));
    let old = names::stamp((NOW - 31 * 24 * HOUR - 60) as u64);
    let new = names::dump_name(19200, (NOW - HOUR) as u64);
    world.file(
        ".local/share/plangraph/backups/keeper-schema-ledger.txt",
        &format!(
            "{old} seq=19200 size=4 sha256=0 verified=yes file=gone\n{} seq=19200 size=4 sha256=0 verified=skipped file={new}\n",
            names::stamp((NOW - HOUR) as u64)
        ),
    );
    let seen = world.check(Value::Null, NOW);
    assert_eq!(subjects(&seen), ["keeper-host", "compact", "restore"]);
}

#[test]
fn a_setting_that_names_no_copy_host_alarms_without_showing_the_file() {
    let mut world = World::new();
    world.local(HOUR);
    world.file(
        ".config/plangraph/keeper-backup.env",
        "PGPASSWORD=fixture\n",
    );
    let seen = world.check(Value::Null, NOW);
    assert_eq!(subjects(&seen), ["copy-hosts"]);
    assert!(!format!("{:?}{}", seen.signals, seen.data).contains("fixture"));
}
