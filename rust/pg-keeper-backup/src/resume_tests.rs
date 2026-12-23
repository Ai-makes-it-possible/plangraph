//! Tests of the recovery in `resume.rs`.

use super::{names, recover};
use crate::ledger::{self, LEDGER_NAME};
use std::cell::Cell;
use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const DUMP: &str = "PGDMP";

/// A folder with the temporary file of a dump that only the ledger names, `end` after its line.
fn left(end: &str) -> (tempfile::TempDir, String, String) {
    let tmp = tempfile::tempdir().unwrap();
    let file = names::dump_name(19200, 1_700_000_000);
    let part = names::part_name(&file);
    fs::write(tmp.path().join(&part), DUMP).unwrap();
    let (sha256, size) = super::hashed(&tmp.path().join(&part)).unwrap();
    let entry = ledger::Entry {
        stamp: names::stamp(1_700_000_000),
        seq: 19200,
        size,
        sha256,
        file: file.clone(),
        verified: "yes",
    };
    fs::write(tmp.path().join(LEDGER_NAME), entry.line() + end).unwrap();
    (tmp, file, part)
}

#[test]
fn a_full_disk_gets_room_before_a_named_temporary_file_is_linked() {
    let (tmp, file, _) = left("\n");
    let dir = tmp.path();
    let stale = names::part_name(&names::dump_name(19201, 1_700_090_000));
    fs::write(dir.join(&stale), DUMP).unwrap();
    let full = |part: &Path, target: &Path| {
        if dir.join(&stale).exists() {
            return Err(io::ErrorKind::StorageFull.into());
        }
        fs::hard_link(part, target)
    };
    let mut text = ledger::read(dir).unwrap();
    let (_, taken) = recover(dir, Some(&mut text), &full, &synced).unwrap();
    assert_eq!(taken, std::slice::from_ref(&file));
    assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), DUMP);
}

#[test]
fn a_link_is_tried_twice_and_without_it_a_cut_record_stays_open() {
    for failures in [1, 2] {
        let (tmp, file, part) = left("");
        let dir = tmp.path();
        let cut = ledger::read(dir).unwrap();
        let to_fail = Cell::new(failures);
        let link = |part: &Path, target: &Path| {
            if to_fail.get() > 0 {
                to_fail.set(to_fail.get() - 1);
                return Err(io::ErrorKind::StorageFull.into());
            }
            fs::hard_link(part, target)
        };
        let mut text = cut.clone();
        let done = recover(dir, Some(&mut text), &link, &synced);
        let linked = failures == 1;
        assert_eq!(done.is_ok(), linked, "{done:?}");
        assert_eq!(dir.join(file).exists(), linked);
        assert_eq!(dir.join(part).exists(), !linked);
        let end = if linked { "\n" } else { "" };
        assert_eq!(ledger::read(dir).unwrap(), cut + end);
    }
}

fn synced(_: &Path) -> io::Result<()> {
    Ok(())
}

type Setup = fn(&Path, &Path, &Path);
type Link = fn(&Path, &Path) -> io::Result<()>;
type Sync = fn(&Path) -> io::Result<()>;

fn empty_digest(ledger: &Path, end: &str) {
    let line = fs::read_to_string(ledger).unwrap();
    let (head, tail) = line.split_once("sha256=").unwrap();
    let tail = &tail[tail.find(' ').unwrap()..];
    fs::write(ledger, format!("{head}sha256={tail}{end}")).unwrap();
}

#[test]
fn a_cut_record_stays_open_unless_its_file_is_proven() {
    let link: Link = |part, target| fs::hard_link(part, target);
    let late: Link = |part, target| {
        fs::write(target, "other")?;
        fs::hard_link(part, target)
    };
    let ok: Sync = synced;
    let unsynced: Sync = |_| Err(io::Error::other("sync failed"));
    let plain: Setup = |_, _, _| {};
    // (the folder, link, sync, whether the error names the temporary file, its words)
    let cases: [(Setup, Link, Sync, bool, &str); 10] = [
        (
            |_, part, _| fs::set_permissions(part, Permissions::from_mode(0o000)).unwrap(),
            link,
            ok,
            true,
            "denied",
        ),
        (
            |_, _, file| fs::create_dir(file).unwrap(),
            link,
            ok,
            false,
            "not a regular file",
        ),
        (
            |_, _, file| fs::write(file, "other").unwrap(),
            link,
            ok,
            false,
            "not the file",
        ),
        (
            |_, _, file| fs::write(file, DUMP).unwrap(),
            link,
            ok,
            true,
            "exists",
        ),
        (plain, late, ok, true, "exists"),
        (plain, link, unsynced, true, "sync failed"),
        (
            |_, part, file| fs::rename(part, file).unwrap(),
            link,
            unsynced,
            false,
            "sync failed",
        ),
        (
            |_, part, _| fs::write(part, "PGD").unwrap(),
            link,
            ok,
            false,
            "no file holds",
        ),
        (
            |ledger, _, _| empty_digest(ledger, ""),
            link,
            ok,
            true,
            "empty digest",
        ),
        (
            |ledger, _, _| empty_digest(ledger, "\n"),
            link,
            ok,
            true,
            "empty digest",
        ),
    ];
    for (setup, link, sync, names_part, words) in cases {
        let (tmp, file, part) = left("");
        let dir = tmp.path();
        let (file, part) = (dir.join(file), dir.join(part));
        setup(&dir.join(LEDGER_NAME), &part, &file);
        let before = ledger::read(dir).unwrap();
        let state = || (part.exists(), fs::read(&part).ok());
        let had = state();
        let mut text = before.clone();
        let error = recover(dir, Some(&mut text), &link, &sync).expect_err(words);
        let named = if names_part { &part } else { &file };
        assert!(error.contains(named.to_str().unwrap()), "{words}: {error}");
        assert!(error.contains(words), "{words}: {error}");
        assert_eq!(ledger::read(dir).unwrap(), before, "{words}");
        assert_eq!(state(), had, "{words}");
    }
}

#[test]
fn a_foreign_file_at_the_name_keeps_the_temporary_file_of_a_whole_record() {
    let (tmp, file, part) = left("\n");
    let dir = tmp.path();
    fs::write(dir.join(file), "other").unwrap();
    let mut text = ledger::read(dir).unwrap();
    let link = |part: &Path, target: &Path| fs::hard_link(part, target);
    recover(dir, Some(&mut text), &link, &synced).unwrap();
    assert!(dir.join(part).exists());
}
