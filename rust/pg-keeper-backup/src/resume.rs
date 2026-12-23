//! What earlier runs left in the backup folder, for a run that holds the run lock.

use crate::pg::Pg;
use crate::{check_dump, copy, ledger, names, retention, Verify};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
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
    let sync = |dir: &Path| fs::File::open(dir)?.sync_all();
    let (files, mut taken) = recover(dir, text.as_mut(), &link, &sync)?;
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

/// Settle what an earlier run left. A temporary file is wanted if it holds the digest of the cut
/// record of its dump, or else of the last record with `verified=yes`; the others are deleted
/// first, which gives a full disk room. A wanted one gets the name by `link`, once more if that
/// failed, and goes once it is that very file and `sync` made the name durable. A cut last
/// record in `text` is ended only when the file it names was read whole with its digest, is at
/// that name, and `sync` succeeded. Every other outcome for it, or a record with an empty digest
/// that has a temporary file, is an error that names the path and leaves the ledger and that
/// file as they are. Returns the files of the folder and the dumps this call named or ended.
fn recover(
    dir: &Path,
    mut text: Option<&mut String>,
    link: &dyn Fn(&Path, &Path) -> io::Result<()>,
    sync: &dyn Fn(&Path) -> io::Result<()>,
) -> Result<(Vec<String>, Vec<String>), String> {
    let at = |path: &Path, error: io::Error| format!("{}: {error}", path.display());
    // A cut record counts at once, as it may name a temporary file.
    let cut = text.as_deref_mut().and_then(ledger::count_cut_record);
    // Whether the file of the cut record is at its name; a temporary file may hold it instead.
    let mut there = false;
    if let Some(cut) = &cut {
        let target = dir.join(&cut.file);
        match digest(&target).map_err(|e| at(&target, e))? {
            Some(found) if found != cut.sha256 => {
                let target = target.display();
                return Err(format!("{target}: not the file of its ledger record"));
            }
            found => there = found.is_some(),
        }
    }
    let (mut files, mut wanted, mut stale) = (Vec::new(), Vec::new(), Vec::new());
    for name in retention::files(dir).map_err(|e| at(dir, e))? {
        let Some(file) = names::part_of(&name) else {
            files.push(name);
            continue;
        };
        // Without the ledger nothing is known to be safe to delete.
        let Some(text) = text.as_deref() else {
            continue;
        };
        let part = dir.join(&name);
        if ledger::lacks_digest(text, file) {
            let part = part.display();
            return Err(format!("{part}: its ledger record has an empty digest"));
        }
        let of_cut = cut.as_ref().filter(|cut| cut.file == file);
        let record = ledger::records(text).filter(|r| r.file == file).last();
        let tested = record.filter(|r| r.verified == "yes").map(|r| r.sha256);
        let Some(sha256) = of_cut.map(|cut| cut.sha256.as_str()).or(tested) else {
            stale.push(part);
            continue;
        };
        match digest(&part) {
            Ok(Some(found)) if found == sha256 => {
                let new = !dir.join(file).exists();
                wanted.push((part, file.to_owned(), new));
            }
            Ok(_) => stale.push(part),
            Err(error) if of_cut.is_some() => return Err(at(&part, error)),
            Err(error) => eprintln!("pg-keeper-backup: {name}: kept: {error}"),
        }
    }
    if let Some(cut) = &cut {
        if !there && !wanted.iter().any(|(_, file, _)| *file == cut.file) {
            let target = dir.join(&cut.file);
            let target = target.display();
            return Err(format!("{target}: no file holds the digest of its record"));
        }
    }
    // A leftover that stays is no reason to lose this run's dump.
    stale.iter().for_each(|part| drop(fs::remove_file(part)));
    let mut taken = Vec::new();
    let mut last_error = String::new();
    for _ in 0..2 {
        wanted.retain(|(part, file, new)| {
            let given = give(part, &dir.join(file), link).and_then(|()| sync(dir));
            match given {
                Ok(()) => {
                    if *new {
                        taken.push(file.clone());
                    }
                    drop(fs::remove_file(part));
                }
                Err(ref error) => last_error = error.to_string(),
            }
            given.is_err()
        });
    }
    files.extend(taken.iter().cloned());
    for (part, file, _) in &wanted {
        let part = part.display();
        if cut.as_ref().is_some_and(|cut| cut.file == *file) {
            return Err(format!("{part}: {last_error}"));
        }
        eprintln!("pg-keeper-backup: {part}: kept: {last_error}");
    }
    if let Some(cut) = cut {
        sync(dir).map_err(|e| at(&dir.join(&cut.file), e))?;
        ledger::end_open_line(dir).map_err(|e| format!("ledger: {e}"))?;
        if cut.of_dump && !taken.contains(&cut.file) {
            taken.push(cut.file);
        }
    }
    Ok((files, taken))
}

/// Give `part` the name `target` by `link`. Only this very file at that name counts, whether
/// the link made it or found it there.
fn give(
    part: &Path,
    target: &Path,
    link: &dyn Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let linked = link(part, target);
    let id = |path: &Path| fs::symlink_metadata(path).map(|m| (m.dev(), m.ino()));
    if id(target).is_ok_and(|found| id(part).is_ok_and(|own| own == found)) {
        return Ok(());
    }
    linked?;
    Err(io::Error::other("another file has its name"))
}

/// The sha256 of the regular file at `path`, read whole; `None` when nothing has that name.
fn digest(path: &Path) -> io::Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_file() => hashed(path).map(|(sha256, _)| Some(sha256)),
        Ok(_) => Err(io::Error::other("not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The sha256 and size of a file that exists already.
pub(crate) fn hashed(path: &Path) -> io::Result<(String, u64)> {
    let mut out = ledger::Hashing::new(io::sink());
    io::copy(&mut fs::File::open(path)?, &mut out)?;
    out.finish()
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod tests;
