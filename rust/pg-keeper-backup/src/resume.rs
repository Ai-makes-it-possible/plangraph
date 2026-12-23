//! What earlier runs left in the backup folder, for a run that holds the run lock.

use crate::pg::Pg;
use crate::{check_dump, copy, ledger, names, retention, Verify};
use std::fs;
use std::io;
use std::path::Path;

/// [`recover`] the temporary files. With `verify`, take each plain dump, oldest first: one
/// without a ledger line is restore-tested and recorded (one that fails is named and stays),
/// and every tested one gets the copies that the ledger does not show, from the registry and
/// with the retention days of `copies`. Returns the dumps that this call named or recorded,
/// or whose cut record it ended.
pub(crate) fn left_over(
    pg: &dyn Pg,
    dir: &Path,
    schema: &str,
    now: u64,
    verify: Option<&Verify>,
    copies: Option<(&Path, usize)>,
) -> Result<Vec<String>, String> {
    let at_dir = |e: io::Error| format!("{}: {e}", dir.display());
    // Without the ledger nothing is known to be unrecorded or safe to delete.
    let text = ledger::read(dir).inspect_err(|e| eprintln!("pg-keeper-backup: ledger: {e}"));
    let mut text = text.ok();
    let link = |part: &Path, target: &Path| fs::hard_link(part, target);
    let (files, mut taken) = recover(dir, text.as_mut(), &link)?;
    let mut dumps = Vec::new();
    for file in files {
        if let Some((seq, stamp)) = names::parse(&file) {
            dumps.push((stamp.to_owned(), seq, file));
        }
    }
    dumps.sort();
    let (Some(verify), Some(text)) = (verify, &text) else {
        return Ok(taken);
    };
    for (_, seq, file) in dumps {
        let record = ledger::records(text).filter(|r| r.file == file).last();
        let (unrecorded, path) = (record.is_none(), dir.join(&file));
        let (stamp, sha256) = match record {
            Some(r) if r.verified == "yes" => (names::stamp(r.at), r.sha256.to_owned()),
            Some(_) => continue,
            None => {
                let (tables, min_seq) = (verify.tables, verify.min_seq);
                if let Err(error) = check_dump(pg, &path, &file, seq, schema, tables, min_seq) {
                    eprintln!("pg-keeper-backup: {file}: left unrecorded: {error}");
                    continue;
                }
                let (sha256, _) = hashed(&path).map_err(at_dir)?;
                (names::stamp(now), sha256)
            }
        };
        let size = fs::metadata(&path).map_err(at_dir)?.len();
        let entry = ledger::Entry {
            stamp,
            seq,
            size,
            sha256,
            file,
            verified: "yes",
        };
        if unrecorded {
            ledger::append(dir, &entry)
                .map_err(|e| format!("ledger: {e}; {} has no ledger line", entry.file))?;
            taken.push(entry.file.clone());
        }
        if let Some((registry, days)) = copies {
            let made = copy::to_hosts(registry, dir, &entry)
                .map_err(|e| format!("ledger: {e}; copies not recorded"))?;
            // At once: the copy of this run's own dump may need the room, or may fail.
            copy::prune_hosts(&made, &entry.file, days);
        }
    }
    Ok(taken)
}

/// Settle what an earlier run left, in an order that gives a full disk room: every temporary
/// file that no whole line of `text` names is deleted, then a cut last record is ended, then
/// the named files get their names by `link`, once more each if that failed. A cut record whose
/// file still has none stays open, and the error keeps this run from appending after it.
/// Returns the files of the folder and the dumps that this call named or ended.
fn recover(
    dir: &Path,
    mut text: Option<&mut String>,
    link: &dyn Fn(&Path, &Path) -> io::Result<()>,
) -> Result<(Vec<String>, Vec<String>), String> {
    let at_dir = |e: io::Error| format!("{}: {e}", dir.display());
    // A cut record counts at once, as it may name a temporary file.
    let cut = text.as_deref_mut().and_then(ledger::count_cut_record);
    let (mut files, mut named) = (Vec::new(), Vec::new());
    for name in retention::files(dir).map_err(at_dir)? {
        match (names::part_of(&name), &text) {
            (None, _) => files.push(name),
            (Some(file), Some(text)) => match only_copy(dir, &name, file, text) {
                Ok(true) => named.push((dir.join(&name), file.to_owned())),
                // A leftover that stays is no reason to lose this run's dump.
                Ok(false) => drop(fs::remove_file(dir.join(&name))),
                Err(error) => eprintln!("pg-keeper-backup: {name}: kept: {error}"),
            },
            (Some(_), None) => {}
        }
    }
    let cut_dump = cut.as_ref().and_then(Option::as_ref);
    // The record that names a temporary file is ended only once that file has its name.
    let waits = cut_dump.is_some_and(|dump| named.iter().any(|(_, file)| file == dump));
    let end = || ledger::end_open_line(dir).map_err(|e| format!("ledger: {e}"));
    if cut.is_some() && !waits {
        end()?;
    }
    let mut taken = Vec::new();
    let mut last_error = String::new();
    for _ in 0..2 {
        named.retain(|(part, file)| {
            let target = dir.join(file);
            let given = if target.exists() {
                Ok(())
            } else {
                link(part, &target)
            };
            let given = given.and_then(|()| fs::File::open(dir)?.sync_all());
            match given {
                Ok(()) => {
                    if !taken.contains(file) {
                        taken.push(file.clone());
                    }
                    drop(fs::remove_file(part));
                }
                Err(ref error) => last_error = error.to_string(),
            }
            given.is_err()
        });
    }
    for (part, _) in &named {
        eprintln!("pg-keeper-backup: {}: kept: {last_error}", part.display());
    }
    files.extend(taken.iter().cloned());
    if let Some(dump) = cut_dump {
        if waits {
            if !dir.join(dump).exists() {
                return Err(format!("{dump}: its file has no name yet: {last_error}"));
            }
            end()?;
        }
        taken.push(dump.clone());
    }
    Ok((files, taken))
}

/// Whether the temporary file `part` is the only copy of the dump `file`: the ledger shows that
/// tested dump with its sha256 and no file has its name, as the released program wrote the
/// line before the name.
fn only_copy(dir: &Path, part: &str, file: &str, text: &str) -> io::Result<bool> {
    let line = ledger::records(text).filter(|r| r.file == file).last();
    match line.filter(|r| r.verified == "yes" && !dir.join(file).exists()) {
        Some(line) => Ok(hashed(&dir.join(part))?.0 == line.sha256),
        None => Ok(false),
    }
}

/// The sha256 and size of a file that exists already.
pub(crate) fn hashed(path: &Path) -> io::Result<(String, u64)> {
    let mut out = ledger::Hashing::new(io::sink());
    io::copy(&mut fs::File::open(path)?, &mut out)?;
    out.finish()
}

#[cfg(test)]
mod tests {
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
        let (_, taken) = recover(dir, Some(&mut text), &full).unwrap();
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
            let done = recover(dir, Some(&mut text), &link);
            let linked = failures == 1;
            assert_eq!(done.is_ok(), linked, "{done:?}");
            assert_eq!(dir.join(file).exists(), linked);
            assert_eq!(dir.join(part).exists(), !linked);
            let end = if linked { "\n" } else { "" };
            assert_eq!(ledger::read(dir).unwrap(), cut + end);
        }
    }
}
