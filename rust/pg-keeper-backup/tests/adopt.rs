//! A retry in the minute of a run that published its dump and could not record it.

#[path = "support/fleet.rs"]
mod fleet;

use fleet::{dumps, seed, text, Fleet, UNIT};
use pg_keeper_backup::names;
use std::fs;

/// What the fake `pg_dump` writes.
const DUMP: &str = "PGDMP seq=19200";

/// The names a run started now may give its dump: this minute's or the next one's.
fn made() -> [String; 2] {
    let now = names::now_secs();
    [now, now + 60].map(|at| names::dump_name(19200, at))
}

#[test]
fn a_published_dump_without_its_line_is_recorded_and_the_run_goes_on() {
    // the same bytes, other bytes that pass the restore test, and a run without the test
    let skipped: &[&str] = &["dump", "--copy"];
    for (args, bytes, verified) in [
        (&UNIT[..], DUMP, "yes"),
        (&UNIT[..], "PGDMP seq=19201", "yes"),
        (skipped, DUMP, "skipped"),
    ] {
        let fleet = Fleet::new();
        let names = made().map(|name| match verified {
            "yes" => name,
            _ => names::skipped(&name),
        });
        seed(&fleet.local, names.iter().map(String::as_str), bytes);
        let out = fleet.run_with(args, &[]);
        assert!(out.status.success(), "{}", text(&out));
        let ledger = fleet.ledger();
        let (record, name) = names
            .iter()
            .find_map(|name| {
                let suffix = format!("verified={verified} file={name}");
                let line = ledger.lines().find(|line| line.ends_with(&suffix))?;
                Some((line, name))
            })
            .unwrap_or_else(|| panic!("no record: {ledger}"));
        assert!(
            record.contains(&format!("size={} ", bytes.len())),
            "{record}"
        );
        let copy = fleet.host("compact").join(name);
        match verified {
            "yes" => assert_eq!(fs::read_to_string(copy).unwrap(), bytes),
            _ => assert!(dumps(&fleet.host("compact")).is_empty()),
        }
    }
}

#[test]
fn an_archive_that_is_recorded_or_cannot_be_trusted_is_left_as_it_is() {
    // too old to pass the restore test, other bytes without one, and one with its line
    for (args, bytes, recorded) in [
        (&UNIT[..], "PGDMP seq=19100", false),
        (&["dump"][..], "other", false),
        (&UNIT[..], DUMP, true),
    ] {
        let fleet = Fleet::new();
        let names = made().map(|name| match args.contains(&"--verify") {
            true => name,
            false => names::skipped(&name),
        });
        seed(&fleet.local, names.iter().map(String::as_str), bytes);
        let line = |name: &String| {
            let stamp = "20261106T2000Z";
            format!("{stamp} seq=19200 size=1 sha256=0 verified=yes file={name}\n")
        };
        let before: String = names.iter().filter(|_| recorded).map(line).collect();
        fs::write(fleet.local.join("keeper-schema-ledger.txt"), &before).unwrap();
        let out = fleet.run_with(args, &[]);
        assert!(!out.status.success(), "{}", text(&out));
        assert!(text(&out).contains("already exists"), "{}", text(&out));
        assert_eq!(fleet.ledger(), before);
        for name in names {
            assert_eq!(fs::read_to_string(fleet.local.join(name)).unwrap(), bytes);
        }
    }
}
