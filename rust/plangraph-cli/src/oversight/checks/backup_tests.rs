use super::{evaluate, Context, Observation};
use crate::oversight::{
    config::{Config, BUILTIN},
    probe_fake::FakeProbe,
};
use pg_keeper_backup::{copy, names};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const NOW: i64 = 1_794_000_000;
const HOUR: i64 = 3_600;
const COPIES: [&str; 2] = ["compact", "workstation"];
const FOLDER: &str = ".local/share/plangraph/backups";
const LEDGER: &str = ".local/share/plangraph/backups/keeper-schema-ledger.txt";

/// A keeper host whose two copy hosts are the other entries of the example registry.
struct World {
    home: tempfile::TempDir,
    probe: FakeProbe,
}

fn listing(host: &str) -> String {
    let command = copy::list_command(&format!("/srv/{host}/dumps"));
    format!("ssh -o BatchMode=yes -o ConnectTimeout=5 -- {host} {command}")
}

impl World {
    fn new() -> Self {
        let world = Self {
            home: tempfile::tempdir().unwrap(),
            probe: FakeProbe::default(),
        };
        world.registry(true);
        world
    }

    fn registry_path(&self) -> PathBuf {
        self.home.path().join(".config/plangraph/hosts.json")
    }

    /// Write the registry, with or without a dump folder in each host's entry.
    fn registry(&self, folders: bool) {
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
            if folders {
                host["env"] = json!({"PG_KEEPER_BACKUP_DIR": format!("/srv/{id}/dumps")});
            } else {
                host.as_object_mut().unwrap().remove("env");
            }
        }
        registry["public_repos"] = json!([]);
        let path = self.registry_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, registry.to_string()).unwrap();
    }

    fn file(&mut self, path: &str, data: &str) {
        let path = self.home.path().join(path);
        self.probe.file(path, 1, NOW, data);
    }

    /// The keeper host's folder and ledger hold one verified dump of this age.
    fn local(&mut self, age: i64) {
        self.probe.files.clear();
        let at = (NOW - age) as u64;
        let name = names::dump_name(19200, at);
        self.file(&format!("{FOLDER}/{name}"), "dump");
        let stamp = names::stamp(at);
        self.file(
            LEDGER,
            &format!("{stamp} seq=19200 size=4 sha256=0 verified=yes file={name}\n"),
        );
    }

    fn remote(&mut self, host: &str, age: i64) {
        let name = names::dump_name(19200, (NOW - age) as u64);
        self.probe
            .commands
            .insert(listing(host), (0, format!("notes.txt\0{name}\0")));
    }

    fn answer(&mut self, host: &str, code: i32) {
        self.probe
            .commands
            .insert(listing(host), (code, String::new()));
    }

    fn all(&mut self, age: i64) {
        self.local(age);
        for host in COPIES {
            self.remote(host, age);
        }
    }

    /// The other two places got a fresh dump at `NOW + since`.
    fn all_but_compact(&mut self, since: i64) {
        self.local(-since);
        self.remote("workstation", -since);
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
    world.all(26 * HOUR + 60);
    let late = world.check(Value::Null, NOW);
    // the hosts in the registry's order
    assert_eq!(subjects(&late), ["_keeper", "workstation", "compact"]);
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
    world.answer("compact", 255);
    world.all_but_compact(25 * HOUR);
    let soon = world.check(first.data, NOW + 25 * HOUR);
    assert!(subjects(&soon).is_empty(), "{:?}", soon.signals);
    world.all_but_compact(26 * HOUR + 60);
    let late = world.check(soon.data, NOW + 26 * HOUR + 60);
    assert_eq!(subjects(&late), ["compact"]);
    assert!(late.signals[0].summary.contains("cannot be read"));
    world.all_but_compact(26 * HOUR + 30 * 60);
    let still = world.check(late.data, NOW + 26 * HOUR + 30 * 60);
    assert_eq!(subjects(&still), ["compact"]);
    world.all_but_compact(27 * HOUR);
    world.remote("compact", -27 * HOUR);
    let back = world.check(still.data, NOW + 27 * HOUR);
    assert!(subjects(&back).is_empty(), "{:?}", back.signals);
    // a saved time at the edge of the number range is old, not a crash
    world.answer("compact", 255);
    let broken = json!({"compact": {"read_at": i64::MIN, "alarm": null}});
    assert_eq!(subjects(&world.check(broken, NOW + 27 * HOUR)), ["compact"]);
}

#[test]
fn a_missing_folder_alarms_at_once_and_so_does_one_without_a_verified_dump() {
    let mut world = World::new();
    world.all(HOUR);
    // the listing's own status for a folder that is not there
    world.answer("compact", 3);
    let old = names::stamp((NOW - 31 * 24 * HOUR - 60) as u64);
    let fresh = names::dump_name(19200, (NOW - HOUR) as u64);
    world.probe.files.clear();
    // neither a dump without a restore test nor a folder with a dump name counts
    world.file(&format!("{FOLDER}/{}", names::skipped(&fresh)), "dump");
    world.file(&format!("{FOLDER}/{fresh}"), "");
    let folder = world.home.path().join(FOLDER).join(&fresh);
    world.probe.files.get_mut(&folder).unwrap().0.file = false;
    let gone = names::dump_name(19200, (NOW - 31 * 24 * HOUR - 60) as u64);
    world.file(
        LEDGER,
        &format!("{old} seq=19200 size=4 sha256=0 verified=yes file={gone}\n"),
    );
    let seen = world.check(Value::Null, NOW);
    assert_eq!(subjects(&seen), ["_keeper", "restore:", "compact"]);
}

#[test]
fn an_untested_dump_under_a_plain_name_does_not_count_as_fresh() {
    let mut world = World::new();
    world.all(HOUR);
    world.local(27 * HOUR);
    let tested = names::dump_name(19200, (NOW - 27 * HOUR) as u64);
    let plain = names::dump_name(19200, (NOW - HOUR) as u64);
    world.file(&format!("{FOLDER}/{plain}"), "dump");
    // without a record it counts
    assert!(subjects(&world.check(Value::Null, NOW)).is_empty());
    let line = |verified: &str, file: &str| {
        let stamp = names::stamp((NOW - HOUR) as u64);
        format!("{stamp} seq=19200 size=4 sha256=0 verified={verified} file={file}\n")
    };
    let ledger = line("yes", &tested) + &line("skipped", &plain);
    world.file(LEDGER, &ledger);
    assert_eq!(subjects(&world.check(Value::Null, NOW)), ["_keeper"]);
    // the last record of the file is the one that says
    world.file(LEDGER, &(ledger + &line("yes", &plain)));
    assert!(subjects(&world.check(Value::Null, NOW)).is_empty());
}

#[test]
fn a_registry_without_a_dump_folder_alarms() {
    let mut world = World::new();
    world.registry(false);
    world.local(HOUR);
    let seen = world.check(Value::Null, NOW);
    assert_eq!(subjects(&seen), ["_copy-hosts"]);
}

#[test]
fn an_unreadable_registry_hides_no_place_and_known_hosts_keep_their_count() {
    let mut world = World::new();
    world.all(HOUR);
    world.remote("workstation", 30 * HOUR);
    let first = world.check(Value::Null, NOW);
    assert_eq!(subjects(&first), ["workstation"]);
    std::fs::write(world.registry_path(), "{").unwrap();
    world.local(30 * HOUR);
    let soon = world.check(first.data, NOW + HOUR);
    // the local result is published, and the host's alarm is not cleared
    assert_eq!(subjects(&soon), ["_keeper", "workstation"]);
    assert!(soon.complete);
    let late = world.check(soon.data, NOW + 27 * HOUR);
    assert_eq!(
        subjects(&late),
        ["_keeper", "_copy-hosts", "compact", "workstation"]
    );
}

#[test]
fn a_ledger_that_cannot_be_read_for_a_moment_is_not_an_empty_one() {
    let mut world = World::new();
    world.all(HOUR);
    let first = world.check(Value::Null, NOW);
    assert!(subjects(&first).is_empty(), "{:?}", first.signals);
    world.probe.reads_fail = true;
    let next = world.check(first.data, NOW + HOUR);
    assert!(subjects(&next).is_empty(), "{:?}", next.signals);
    assert_eq!(next.data["_restore-test"]["read_at"], NOW);
    // a folder without a fresh name needs no ledger to say so
    world.local(27 * HOUR);
    let stale = world.check(next.data, NOW + HOUR);
    assert_eq!(subjects(&stale), ["_keeper"]);
    let said = &stale.signals[0].summary;
    assert!(
        said.contains("28h old; ledger not readable"),
        "{:?}",
        stale.signals
    );
}

#[test]
fn an_unreadable_ledger_keeps_its_alarm_and_lets_a_recovered_host_clear() {
    let mut world = World::new();
    world.all(HOUR);
    world.remote("compact", 30 * HOUR);
    world.file(LEDGER, "");
    let first = world.check(Value::Null, NOW);
    assert_eq!(subjects(&first), ["restore:", "compact"]);
    world.probe.reads_fail = true;
    world.remote("compact", HOUR);
    let next = world.check(first.data, NOW + HOUR);
    assert_eq!(subjects(&next), ["restore:"]);
    assert!(next.complete);
}
