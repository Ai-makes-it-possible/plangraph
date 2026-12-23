//! One run at a time, and what earlier runs left behind is taken up first.

#[path = "support/fleet.rs"]
mod fleet;

use fleet::{dumps, files, seed, text, Fleet, UNIT};
use pg_keeper_backup::{ledger, names, LOCK_NAME};
use std::fs;

/// What the fake `pg_dump` writes.
const DUMP: &str = "PGDMP seq=19200";

/// A dump name of the current state, long before now.
fn old(day: u64) -> String {
    names::dump_name(19200, 1_700_000_000 + day * 86_400)
}

/// The files of the ledger's records, in its order.
fn recorded(fleet: &Fleet) -> Vec<String> {
    let text = fleet.ledger();
    ledger::records(&text).map(|r| r.file.to_owned()).collect()
}

#[test]
fn a_second_run_ends_with_a_message_while_another_holds_the_lock() {
    let fleet = Fleet::new();
    seed(&fleet.local, [old(0).as_str()], DUMP);
    let _held = pg_worker_core::lockfile::try_lock(&fleet.local.join(LOCK_NAME)).unwrap();
    let out = fleet.run_with(&UNIT, &[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("another backup run is active"));
    assert_eq!(files(&fleet.local), [LOCK_NAME.to_owned(), old(0)]);
}

#[test]
fn unrecorded_dumps_are_all_taken_oldest_first_and_temporary_files_go() {
    let fleet = Fleet::new();
    // one too old to pass the restore test, and two of runs killed after the link
    seed(&fleet.local, [old(0).as_str()], "PGDMP seq=19100");
    seed(&fleet.local, [old(2).as_str(), old(1).as_str()], DUMP);
    let released = fleet.local.join(names::part_name(&old(2)));
    fs::hard_link(fleet.local.join(old(2)), released).unwrap();
    seed(&fleet.local, [&*format!(".{}.123.part", old(3))], "cut");
    let out = fleet.run_with(&UNIT, &[]);
    assert!(out.status.success(), "{}", text(&out));
    let named = format!("{}: left unrecorded", old(0));
    assert!(text(&out).contains(&named), "{}", text(&out));
    // then the run's own dump
    let taken = recorded(&fleet);
    assert_eq!((&taken[..2], taken.len()), (&[old(1), old(2)][..], 3));
    assert!(!files(&fleet.local).iter().any(|n| n.ends_with(".part")));
    for host in ["compact", "workstation"] {
        assert_eq!(dumps(&fleet.host(host)), dumps(&fleet.local)[1..]);
    }
}

#[test]
fn a_recorded_dump_is_copied_to_the_hosts_that_the_ledger_shows_without_it() {
    let fleet = Fleet::new();
    // tested and recorded, as by a run that stopped before any copy
    assert!(fleet.run_with(&["dump", "--verify"], &[]).status.success());
    let made = dumps(&fleet.local);
    // the next runs find no room for a dump of their own: what is missing is made up before
    for away in ["compact", ""] {
        let env = [("FAKE_DOCKER_FULL", "1"), ("FAKE_SSH_AWAY", away)];
        let out = fleet.run_with(&UNIT, &env);
        assert!(!out.status.success(), "{}", text(&out));
        assert_eq!(files(&fleet.host("workstation")), made);
    }
    assert_eq!(files(&fleet.host("compact")), made);
    let calls = fs::read_to_string(fleet.tmp.path().join("calls.log")).unwrap();
    assert_eq!(calls.matches("scp workstation ").count(), 1, "{calls}");
    assert_eq!(recorded(&fleet), made);
}

#[test]
fn a_retry_in_the_same_minute_records_the_same_bytes_and_refuses_others() {
    for args in [&["dump"][..], &UNIT[..]] {
        for (bytes, same) in [(DUMP, true), ("other", false)] {
            let fleet = Fleet::new();
            let now = names::now_secs();
            // every name that the dump of this minute or the next one may get
            for name in [now, now + 60].map(|at| names::dump_name(19200, at)) {
                seed(&fleet.local, [&*name, &*names::skipped(&name)], bytes);
            }
            let out = fleet.run_with(args, &[]);
            assert_eq!(out.status.success(), same, "{}", text(&out));
            assert_eq!(fleet.local.join(ledger::LEDGER_NAME).exists(), same);
            assert!(same || text(&out).contains("already exists"));
        }
    }
}
