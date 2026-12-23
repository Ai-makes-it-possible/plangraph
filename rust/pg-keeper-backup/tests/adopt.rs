//! One run at a time, and what earlier runs left behind is taken up first.

#[path = "support/fleet.rs"]
mod fleet;

use fleet::{dumps, files, seed, text, Fleet, UNIT};
use pg_keeper_backup::{ledger, names, LOCK_NAME};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

/// What the fake `pg_dump` writes.
const DUMP: &str = "PGDMP seq=19200";

/// A dump name of the current state, long before now.
fn old(day: u64) -> String {
    names::dump_name(19200, 1_700_000_000 + day * 86_400)
}

/// The record of a tested dump `file` that holds [`DUMP`].
fn tested(file: String) -> ledger::Entry {
    let mut hash = ledger::Hashing::new(std::io::sink());
    hash.write_all(DUMP.as_bytes()).unwrap();
    let (sha256, size) = hash.finish().unwrap();
    ledger::Entry {
        stamp: names::stamp(names::now_secs()),
        seq: 19200,
        size,
        sha256,
        file,
        verified: "yes",
    }
}

/// The files of the ledger's records, in its order.
fn recorded(fleet: &Fleet) -> Vec<String> {
    let text = fleet.ledger();
    ledger::records(&text).map(|r| r.file.to_owned()).collect()
}

#[test]
fn a_second_run_waits_for_the_lock_and_then_goes_on() {
    let fleet = Fleet::new();
    fs::create_dir(&fleet.local).unwrap();
    let held = pg_worker_core::lockfile::try_lock(&fleet.local.join(LOCK_NAME)).unwrap();
    let out = std::thread::scope(|s| {
        let run = s.spawn(|| fleet.run_with(&UNIT, &[]));
        std::thread::sleep(Duration::from_secs(3));
        assert!(!run.is_finished(), "the run did not wait");
        drop(held);
        run.join().unwrap()
    });
    assert!(out.status.success(), "{}", text(&out));
    assert!(!text(&out).contains("another backup run"), "{}", text(&out));
    assert_eq!(dumps(&fleet.local).len(), 1);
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
fn a_tested_dump_that_the_released_run_never_named_gets_its_name() {
    let fleet = Fleet::new();
    // The released run wrote the temporary file, then the ledger line, then the name. The
    // second file is not the one that its line describes.
    for (file, bytes) in [(old(1), DUMP), (old(2), "PGD")] {
        seed(&fleet.local, [&*names::part_name(&file)], bytes);
        ledger::append(&fleet.local, &tested(file)).unwrap();
    }
    let out = fleet.run_with(&UNIT, &[("FAKE_DOCKER_FULL", "1")]);
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(dumps(&fleet.local), [old(1)]);
    assert_eq!(fs::read_to_string(fleet.local.join(old(1))).unwrap(), DUMP);
    assert!(!files(&fleet.local).iter().any(|n| n.ends_with(".part")));
    assert_eq!(files(&fleet.host("compact")), [old(1)]);
    assert_eq!(recorded(&fleet), [old(1), old(2)]);
}

#[test]
fn temporary_files_stay_while_the_ledger_cannot_be_read() {
    let fleet = Fleet::new();
    let part = names::part_name(&old(1));
    seed(&fleet.local, [&*part], DUMP);
    fs::create_dir(fleet.local.join(ledger::LEDGER_NAME)).unwrap();
    let out = fleet.run_with(&UNIT, &[]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(fleet.local.join(part).exists());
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
fn a_host_that_takes_a_missing_copy_is_pruned_though_the_new_dump_fails() {
    let fleet = Fleet::new();
    assert!(fleet.run_with(&["dump", "--verify"], &[]).status.success());
    let host = fleet.host("compact");
    let there: Vec<String> = (0..40).map(old).collect();
    seed(&host, there.iter().map(String::as_str), DUMP);
    let out = fleet.run_with(&UNIT, &[("FAKE_DOCKER_FULL", "1")]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(!host.join(&there[0]).exists());
    assert!(host.join(&dumps(&fleet.local)[0]).exists());
}

#[test]
fn a_retry_in_the_same_minute_records_the_same_bytes_once_and_refuses_others() {
    for (args, result) in [(&["dump"][..], "skipped"), (&UNIT[..], "yes")] {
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
            if same {
                let report = String::from_utf8_lossy(&out.stdout);
                let file = report
                    .split_whitespace()
                    .find_map(|field| field.strip_prefix("file="))
                    .unwrap();
                let ledger = fleet.ledger();
                let lines: Vec<_> = ledger::records(&ledger)
                    .filter(|r| r.file == file)
                    .map(|r| r.verified)
                    .collect();
                assert_eq!(lines, [result], "{ledger}");
            }
        }
    }
}

#[test]
fn an_unrecorded_dump_whose_record_lacks_only_its_newline_gets_no_second_record() {
    let fleet = Fleet::new();
    seed(&fleet.local, [old(1).as_str()], DUMP);
    // the append stopped before the newline
    let line = tested(old(1)).line();
    fs::write(fleet.local.join(ledger::LEDGER_NAME), line).unwrap();
    let out = fleet.run_with(&UNIT, &[("FAKE_DOCKER_FULL", "1")]);
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(recorded(&fleet), [old(1)]);
    assert_eq!(files(&fleet.host("compact")), [old(1)]);
}

#[test]
fn leftovers_go_before_a_cut_record_is_ended_and_the_one_it_names_stays() {
    let fleet = Fleet::new();
    // the released run, cut while it wrote the line, and another run's leftover
    seed(&fleet.local, [&*names::part_name(&old(1))], DUMP);
    seed(&fleet.local, [&*names::part_name(&old(2))], "cut");
    let path = fleet.local.join(ledger::LEDGER_NAME);
    fs::write(&path, tested(old(1)).line()).unwrap();
    // as on a full disk: the ledger can be read and not written
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    let out = fleet.run_with(&UNIT, &[]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("ledger:"), "{}", text(&out));
    // the temporary file goes only after its line is ended
    let part = names::part_name(&old(1));
    let [lock, ledger_name] = [LOCK_NAME, ledger::LEDGER_NAME].map(str::to_owned);
    let kept = [lock, part.clone(), ledger_name, old(1)];
    assert_eq!(files(&fleet.local), kept);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let out = fleet.run_with(&UNIT, &[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!fleet.local.join(part).exists());
    assert_eq!(recorded(&fleet)[0], old(1));
}

#[test]
fn a_copy_record_that_lacks_only_its_newline_is_not_sent_or_written_again() {
    let fleet = Fleet::new();
    assert!(fleet.run_with(&UNIT, &[]).status.success());
    let whole = fleet.ledger();
    // the append of the copy record stopped before the newline
    fs::write(fleet.local.join(ledger::LEDGER_NAME), whole.trim_end()).unwrap();
    let out = fleet.run_with(&UNIT, &[("FAKE_DOCKER_FULL", "1")]);
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(fleet.ledger(), whole);
    let calls = fs::read_to_string(fleet.tmp.path().join("calls.log")).unwrap();
    assert_eq!(calls.matches("scp ").count(), 2, "{calls}");
}

#[test]
fn a_file_where_the_copy_folder_should_be_is_refused_unchanged() {
    let fleet = Fleet::new();
    let folder = fleet.host("compact");
    fs::write(&folder, "not a folder").unwrap();
    let mode = || fs::metadata(&folder).unwrap().permissions().mode();
    let before = mode();
    let out = fleet.run_with(&UNIT, &[]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(mode(), before);
    assert!(fleet.ledger().contains("failed=compact "));
}

#[test]
fn a_copy_line_without_a_number_and_a_sha256_names_no_holder() {
    // open, or ended by a later append
    for end in ["", "\n"] {
        let fleet = Fleet::new();
        seed(&fleet.local, [old(1).as_str()], DUMP);
        let (stamp, file) = (names::stamp(names::now_secs()), old(1));
        let copies =
            format!("{stamp} seq= sha256= copied=compact,workstation failed=- file={file}");
        let lines = format!("{}\n{copies}{end}", tested(old(1)).line());
        fs::write(fleet.local.join(ledger::LEDGER_NAME), lines).unwrap();
        let out = fleet.run_with(&UNIT, &[("FAKE_DOCKER_FULL", "1")]);
        assert!(!out.status.success(), "{}", text(&out));
        assert_eq!(files(&fleet.host("compact")), [old(1)], "{}", text(&out));
    }
}

#[test]
fn a_cut_dump_line_without_a_sha256_is_no_record() {
    let fleet = Fleet::new();
    seed(&fleet.local, [old(1).as_str()], DUMP);
    let entry = tested(old(1));
    let line = entry.line().replace(&entry.sha256, "");
    fs::write(fleet.local.join(ledger::LEDGER_NAME), line).unwrap();
    let out = fleet.run_with(&UNIT, &[("FAKE_DOCKER_FULL", "1")]);
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(files(&fleet.host("compact")), [old(1)], "{}", text(&out));
}
