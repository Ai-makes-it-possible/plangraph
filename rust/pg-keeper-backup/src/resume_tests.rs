//! Tests of the recovery in `resume.rs`.

use super::{names, recover};
use crate::ledger::{self, LEDGER_NAME};
use std::cell::Cell;
use std::fs;
use std::io;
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
    let (_, taken) = recover(dir, Some(&mut text), &opened, &full, &synced).unwrap();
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
        let done = recover(dir, Some(&mut text), &opened, &link, &synced);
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
type Open = fn(&Path) -> io::Result<fs::File>;

fn opened(path: &Path) -> io::Result<fs::File> {
    fs::File::open(path)
}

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
    // another file takes the name of the temporary file after it was read
    let swapped: Link = |part, target| {
        let new = part.with_extension("new");
        fs::write(&new, DUMP)?;
        fs::rename(new, part)?;
        fs::hard_link(part, target)
    };
    let ok: Sync = synced;
    let unsynced: Sync = |_| Err(io::Error::other("sync failed"));
    // another file takes the dump name after the file there was read
    let replaced: Sync = |dir| {
        let new = dir.join("new");
        fs::write(&new, DUMP)?;
        fs::rename(new, dir.join(names::dump_name(19200, 1_700_000_000)))
    };
    // reading a file opened for writing fails for every user
    let unread: Open = |path| fs::OpenOptions::new().append(true).open(path);
    let plain: Setup = |_, _, _| {};
    let published: Setup = |_, part, file| fs::rename(part, file).unwrap();
    // (the folder, open, link, sync, whether the error names the temporary file, its words)
    let cases: [(Setup, Open, Link, Sync, bool, &str); 12] = [
        (plain, unread, link, ok, true, "descriptor"),
        (
            |_, _, file| fs::create_dir(file).unwrap(),
            opened,
            link,
            ok,
            false,
            "not a regular file",
        ),
        (
            |_, _, file| fs::write(file, "other").unwrap(),
            opened,
            link,
            ok,
            false,
            "not the file",
        ),
        (
            |_, _, file| fs::write(file, DUMP).unwrap(),
            opened,
            link,
            ok,
            true,
            "exists",
        ),
        (plain, opened, late, ok, true, "exists"),
        (plain, opened, swapped, ok, true, "exists"),
        (published, opened, link, replaced, false, "another file"),
        (plain, opened, link, unsynced, true, "sync failed"),
        (published, opened, link, unsynced, false, "sync failed"),
        (
            |_, part, _| fs::write(part, "PGD").unwrap(),
            opened,
            link,
            ok,
            false,
            "no file holds",
        ),
        (
            |ledger, _, _| empty_digest(ledger, ""),
            opened,
            link,
            ok,
            true,
            "empty digest",
        ),
        (
            |ledger, _, _| empty_digest(ledger, "\n"),
            opened,
            link,
            ok,
            true,
            "empty digest",
        ),
    ];
    for (setup, open, link, sync, names_part, words) in cases {
        let (tmp, file, part) = left("");
        let dir = tmp.path();
        let (file, part) = (dir.join(file), dir.join(part));
        setup(&dir.join(LEDGER_NAME), &part, &file);
        let before = ledger::read(dir).unwrap();
        let state = || (part.exists(), fs::read(&part).ok());
        let had = state();
        let mut text = before.clone();
        let error = recover(dir, Some(&mut text), &open, &link, &sync).expect_err(words);
        let named = if names_part { &part } else { &file };
        assert!(error.contains(named.to_str().unwrap()), "{words}: {error}");
        assert!(error.contains(words), "{words}: {error}");
        assert_eq!(ledger::read(dir).unwrap(), before, "{words}");
        assert_eq!(state(), had, "{words}");
    }
}

#[test]
fn a_failed_last_sync_keeps_the_temporary_file_and_the_next_run_ends_the_record() {
    let (tmp, _, part) = left("");
    let dir = tmp.path();
    let cut = ledger::read(dir).unwrap();
    let link = |part: &Path, target: &Path| fs::hard_link(part, target);
    let synced_once = Cell::new(false);
    let last_fails = |_: &Path| match synced_once.replace(true) {
        true => Err(io::Error::other("sync failed")),
        false => Ok(()),
    };
    let mut text = cut.clone();
    let done = recover(dir, Some(&mut text), &opened, &link, &last_fails);
    assert!(done.is_err_and(|error| error.contains("sync failed")));
    assert_eq!(ledger::read(dir).unwrap(), cut);
    assert!(dir.join(&part).exists());
    let mut text = cut.clone();
    recover(dir, Some(&mut text), &opened, &link, &synced).unwrap();
    assert_eq!(ledger::read(dir).unwrap(), cut + "\n");
    assert!(!dir.join(part).exists());
}

#[test]
fn a_second_temporary_file_with_the_same_bytes_goes_with_the_first() {
    for end in ["", "\n"] {
        let (tmp, file, part) = left(end);
        let dir = tmp.path();
        let second = format!(".{file}.7.part");
        fs::write(dir.join(&second), DUMP).unwrap();
        let link = |part: &Path, target: &Path| fs::hard_link(part, target);
        let mut text = ledger::read(dir).unwrap();
        let (_, taken) = recover(dir, Some(&mut text), &opened, &link, &synced).unwrap();
        assert_eq!(taken, std::slice::from_ref(&file), "{end:?}");
        assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), DUMP);
        assert!(!dir.join(part).exists() && !dir.join(second).exists());
        assert!(ledger::read(dir).unwrap().ends_with('\n'));
    }
}

#[test]
fn a_foreign_file_at_the_name_keeps_the_temporary_file_of_a_whole_record() {
    let (tmp, file, part) = left("\n");
    let dir = tmp.path();
    fs::write(dir.join(file), "other").unwrap();
    let mut text = ledger::read(dir).unwrap();
    let link = |part: &Path, target: &Path| fs::hard_link(part, target);
    recover(dir, Some(&mut text), &opened, &link, &synced).unwrap();
    assert!(dir.join(part).exists());
}
