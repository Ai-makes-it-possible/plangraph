//! What earlier runs left in the backup folder, for a run that holds the run lock.

use crate::pg::Pg;
use crate::{check_dump, copy, ledger, names, retention, Verify};
use std::collections::BTreeSet;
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
    let open = |path: &Path| fs::File::open(path);
    let link = |part: &Path, target: &Path| fs::hard_link(part, target);
    let sync = |dir: &Path| fs::File::open(dir)?.sync_all();
    let (files, mut taken) = recover(dir, text.as_mut(), &open, &link, &sync)?;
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
/// first, which gives a full disk room. A dump gets its name from a wanted one by `link`, once
/// more if that failed, and `sync` makes the name durable; another wanted one of the same dump
/// is then no conflict. A cut last record in `text` is ended only when the file it names was
/// read whole with its digest, is at that name, and `sync` succeeded. The wanted files go as
/// the very last step. Every other outcome for the cut record, or a record with an empty digest
/// that has a temporary file, is an error that names the path and leaves the ledger and that
/// file as they are. Returns the files of the folder and the dumps this call named or ended.
fn recover(
    dir: &Path,
    mut text: Option<&mut String>,
    open: &dyn Fn(&Path) -> io::Result<fs::File>,
    link: &dyn Fn(&Path, &Path) -> io::Result<()>,
    sync: &dyn Fn(&Path) -> io::Result<()>,
) -> Result<(Vec<String>, Vec<String>), String> {
    let at = |path: &Path, error: io::Error| format!("{}: {error}", path.display());
    // A cut record counts at once, as it may name a temporary file.
    let cut = text.as_deref_mut().and_then(ledger::count_cut_record);
    // The file of the cut record at its name; a temporary file may hold it instead.
    let mut there = None;
    if let Some(cut) = &cut {
        let target = dir.join(&cut.file);
        match digest(&target, open).map_err(|e| at(&target, e))? {
            Some((found, _)) if found != cut.sha256 => {
                let target = target.display();
                return Err(format!("{target}: not the file of its ledger record"));
            }
            found => there = found.map(|(_, read)| read),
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
        match digest(&part, open) {
            Ok(Some((found, read))) if found == sha256 => {
                let new = !dir.join(file).exists();
                wanted.push((part, file.to_owned(), read, new));
            }
            Ok(_) => stale.push(part),
            Err(error) if of_cut.is_some() => return Err(at(&part, error)),
            Err(error) => eprintln!("pg-keeper-backup: {name}: kept: {error}"),
        }
    }
    if let Some(cut) = &cut {
        if there.is_none() && !wanted.iter().any(|(_, file, ..)| *file == cut.file) {
            let target = dir.join(&cut.file);
            let target = target.display();
            return Err(format!("{target}: no file holds the digest of its record"));
        }
    }
    // A leftover that stays is no reason to lose this run's dump.
    stale.iter().for_each(|part| drop(fs::remove_file(part)));
    let mut taken = Vec::new();
    // The dumps that have their name on the disk.
    let mut given = BTreeSet::new();
    let mut last_error = String::new();
    for _ in 0..2 {
        for (part, file, read, new) in &wanted {
            if given.contains(file) {
                continue;
            }
            match give(part, &dir.join(file), read, link).and_then(|()| sync(dir)) {
                Ok(()) => {
                    given.insert(file.clone());
                    if *new {
                        taken.push(file.clone());
                    }
                }
                Err(error) => last_error = error.to_string(),
            }
        }
    }
    files.extend(taken.iter().cloned());
    for (part, file, ..) in wanted.iter().filter(|(_, file, ..)| !given.contains(file)) {
        let part = part.display();
        if cut.as_ref().is_some_and(|cut| cut.file == *file) {
            return Err(format!("{part}: {last_error}"));
        }
        eprintln!("pg-keeper-backup: {part}: kept: {last_error}");
    }
    if let Some(cut) = cut {
        let target = dir.join(&cut.file);
        sync(dir).map_err(|e| at(&target, e))?;
        let read = wanted.iter().filter(|(_, file, ..)| *file == cut.file);
        let mut read = there.iter().chain(read.map(|(_, _, read, _)| read));
        if !read.any(|read| is_at(read, &target)) {
            let target = target.display();
            return Err(format!("{target}: another file has its name"));
        }
        ledger::end_open_line(dir).map_err(|e| format!("ledger: {e}"))?;
        if cut.of_dump && !taken.contains(&cut.file) {
            taken.push(cut.file);
        }
    }
    for (part, ..) in wanted.iter().filter(|(_, file, ..)| given.contains(file)) {
        let _ = fs::remove_file(part);
    }
    Ok((files, taken))
}

/// Give `part` the name `target` by `link`. Only the file that was `read` as `part` counts at
/// that name, whether the link made it or found it there.
fn give(
    part: &Path,
    target: &Path,
    read: &fs::File,
    link: &dyn Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let linked = link(part, target);
    if is_at(read, target) {
        return Ok(());
    }
    linked?;
    Err(io::Error::other("another file has its name"))
}

/// Whether the open file `read` is the one that `path` names.
fn is_at(read: &fs::File, path: &Path) -> bool {
    let id = |found: fs::Metadata| (found.dev(), found.ino());
    let named = fs::symlink_metadata(path).map(id);
    named.is_ok_and(|named| read.metadata().map(id).is_ok_and(|own| own == named))
}

/// The sha256 of the regular file at `path`, read whole, and the open file it was read from,
/// which keeps its inode; `None` when nothing has that name.
fn digest(
    path: &Path,
    open: &dyn Fn(&Path) -> io::Result<fs::File>,
) -> io::Result<Option<(String, fs::File)>> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_file() => {
            let read = open(path)?;
            let (sha256, _) = sum(&read)?;
            Ok(Some((sha256, read)))
        }
        Ok(_) => Err(io::Error::other("not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The sha256 and size of a file that exists already.
pub(crate) fn hashed(path: &Path) -> io::Result<(String, u64)> {
    sum(&fs::File::open(path)?)
}

fn sum(mut file: &fs::File) -> io::Result<(String, u64)> {
    let mut out = ledger::Hashing::new(io::sink());
    io::copy(&mut file, &mut out)?;
    out.finish()
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod tests;
