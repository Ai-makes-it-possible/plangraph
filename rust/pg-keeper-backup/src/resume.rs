//! What a run that stopped left in the backup folder, looked at before a new dump is made.

use crate::pg::{LiveState, Pg};
use crate::{check_dump, ledger, names, Verify};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The newest archive of the current Keeper state that has no whole ledger record, or still
/// has the temporary file of a process that is gone: it is restore-tested, recorded, synced
/// and returned, and the run goes on with it instead of dumping again. Temporary files of
/// processes that are gone are removed, that of this archive only once its line is written.
pub(crate) fn left_over(
    pg: &dyn Pg,
    dir: &Path,
    schema: &str,
    live: &LiveState,
    now: u64,
    verify: &Verify,
) -> Result<Option<ledger::Entry>, String> {
    let text = match ledger::read(dir) {
        Ok(text) => text,
        // Without the ledger nothing is known to be unrecorded.
        Err(error) => {
            eprintln!("pg-keeper-backup: ledger: {error}");
            return Ok(None);
        }
    };
    let (last, dead) = scan(dir, live.seq).map_err(|e| format!("{}: {e}", dir.display()))?;
    let last = last.filter(|name| {
        dead.iter().any(|(file, _)| file == name)
            || !ledger::records(&text).any(|record| record.file == name)
    });
    let (mine, others): (Vec<_>, Vec<_>) = dead
        .into_iter()
        .partition(|(file, _)| last.as_ref() == Some(file));
    for (_, part) in others {
        let _ = fs::remove_file(part);
    }
    let Some(file) = last else {
        return Ok(None);
    };
    let path = dir.join(&file);
    let tables = Some(verify.tables.unwrap_or(live.tables));
    let min_seq = verify.min_seq;
    if let Err(error) = check_dump(pg, &path, &file, live.seq, schema, tables, min_seq) {
        eprintln!("pg-keeper-backup: {file}: left unrecorded, dumping again: {error}");
        return Ok(None);
    }
    let (sha256, size) = hashed(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let entry = ledger::Entry {
        stamp: names::stamp(now),
        seq: live.seq,
        size,
        sha256,
        file,
        verified: "yes",
    };
    ledger::append(dir, &entry)
        .map_err(|e| format!("ledger: {e}; {} has no ledger line", entry.file))?;
    for (_, part) in mine {
        let _ = fs::remove_file(part);
    }
    Ok(Some(entry))
}

/// A temporary file of a process that is gone, with the dump name it was written for.
type Dead = (String, PathBuf);

/// The newest plain dump name of state `seq`, and the dead temporary files.
fn scan(dir: &Path, seq: u64) -> io::Result<(Option<String>, Vec<Dead>)> {
    let (mut last, mut dead) = (None, Vec::new());
    for found in fs::read_dir(dir)? {
        let found = found?;
        let name = found.file_name().into_string();
        let (true, Ok(name)) = (found.file_type()?.is_file(), name) else {
            continue;
        };
        if let Some((file, pid)) = names::part_of(&name) {
            if !Path::new(&format!("/proc/{pid}")).exists() {
                dead.push((file, found.path()));
            }
        } else if names::parse(&name).is_some_and(|(of, _)| of == seq) {
            last = last.max(Some(name));
        }
    }
    Ok((last, dead))
}

/// The sha256 and size of a file that exists already.
fn hashed(path: &Path) -> io::Result<(String, u64)> {
    let mut out = ledger::Hashing::new(io::sink());
    io::copy(&mut fs::File::open(path)?, &mut out)?;
    out.finish()
}
