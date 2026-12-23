//! What a run that stopped left behind is finished before a new dump is made.

#[path = "support/fleet.rs"]
mod fleet;

use fleet::{dumps, files, seed, text, Fleet, UNIT};
use pg_keeper_backup::{ledger, names};
use std::fs;
use std::process::Command;

/// What the fake `pg_dump` writes.
const DUMP: &str = "PGDMP seq=19200";
/// The fake has no room for another archive.
const FULL: (&str, &str) = ("FAKE_DOCKER_FULL", "1");

/// A dump name of the current state, long before now.
fn old() -> String {
    names::dump_name(19200, 1_700_000_000)
}

/// The id of a process that has ended.
fn gone() -> u32 {
    let mut child = Command::new("true").spawn().unwrap();
    child.wait().unwrap();
    child.id()
}

/// A ledger record of a passed restore test of `file`.
fn record(file: &str) -> String {
    format!("20261106T2000Z seq=19200 size=15 sha256=0 verified=yes file={file}\n")
}

/// The run finished the archive `name`, which now has `records`, and made no other dump.
fn finished(fleet: &Fleet, name: &str, records: usize) {
    let text = fleet.ledger();
    let of_file = ledger::records(&text)
        .filter(|r| r.file == name && r.verified == "yes")
        .count();
    assert_eq!(of_file, records, "{text}");
    assert_eq!(dumps(&fleet.local), [name]);
    for host in ["compact", "workstation"] {
        assert_eq!(files(&fleet.host(host)), [name], "{host}");
    }
}

#[test]
fn an_archive_without_its_line_is_finished_instead_of_a_second_dump() {
    // stopped after the link, and by a release that removed its temporary file
    for linked in [true, false] {
        let fleet = Fleet::new();
        seed(&fleet.local, [old().as_str()], DUMP);
        if linked {
            let part = fleet.local.join(names::part_name(&old(), gone()));
            fs::hard_link(fleet.local.join(old()), part).unwrap();
        }
        // of a process that runs, and of one that is gone before it published
        let next = names::dump_name(19200, 1_700_086_400);
        let live = names::part_name(&next, std::process::id());
        let dead = names::part_name(&next, gone());
        seed(&fleet.local, [live.as_str(), dead.as_str()], "cut");
        let out = fleet.run_with(&UNIT, &[FULL]);
        assert!(out.status.success(), "{}", text(&out));
        finished(&fleet, &old(), 1);
        let parts: Vec<_> = files(&fleet.local)
            .into_iter()
            .filter(|name| name.ends_with(".part"))
            .collect();
        assert_eq!(parts, [live], "{linked}");
    }
}

#[test]
fn after_a_ledger_sync_that_failed_the_retry_records_and_copies_again() {
    let fleet = Fleet::new();
    let path = fleet.local.join(ledger::LEDGER_NAME);
    fs::create_dir(&fleet.local).unwrap();
    // it takes the line and refuses the sync
    std::os::unix::fs::symlink("/dev/null", &path).unwrap();
    let out = fleet.run_with(&UNIT, &[]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("ledger: "), "{}", text(&out));
    let [name] = dumps(&fleet.local).try_into().unwrap();
    // the line of the failed run can still be there
    fs::remove_file(&path).unwrap();
    fs::write(&path, record(&name)).unwrap();
    let out = fleet.run_with(&UNIT, &[FULL]);
    assert!(out.status.success(), "{}", text(&out));
    finished(&fleet, &name, 2);
    assert!(!files(&fleet.local).iter().any(|n| n.ends_with(".part")));
}

#[test]
fn an_archive_that_is_recorded_or_fails_the_test_or_had_none_is_left_as_it_is() {
    for (file, bytes, before) in [
        // too old to pass the restore test
        (old(), "PGDMP seq=19100", String::new()),
        (old(), DUMP, record(&old())),
        (names::skipped(&old()), DUMP, String::new()),
    ] {
        let fleet = Fleet::new();
        seed(&fleet.local, [file.as_str()], bytes);
        fs::write(fleet.local.join(ledger::LEDGER_NAME), &before).unwrap();
        let out = fleet.run_with(&UNIT, &[]);
        assert!(out.status.success(), "{}", text(&out));
        assert_eq!(fs::read_to_string(fleet.local.join(&file)).unwrap(), bytes);
        // the run made its own dump, and only that one is recorded and copied
        let added = fleet.ledger().strip_prefix(&before).unwrap().to_owned();
        assert!(!added.contains(&file), "{added}");
        let copied = files(&fleet.host("compact"));
        assert!(copied.len() == 1 && copied[0] != file, "{copied:?}");
    }
}
