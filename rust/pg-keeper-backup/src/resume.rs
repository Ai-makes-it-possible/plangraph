//! What earlier runs left in the backup folder, for a run that holds the run lock.

use crate::pg::Pg;
use crate::{check_dump, copy, ledger, names, retention, Verify};
use std::fs;
use std::io;
use std::path::Path;

/// [`settle`] every temporary file. With `verify`, take each plain dump, oldest first: one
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
    // A cut record counts at once, as it may name a temporary file, and is ended on disk only
    // after the leftovers are gone, which makes room on a full disk.
    let cut = text.as_mut().and_then(ledger::count_cut_record);
    let (mut dumps, mut taken) = (Vec::new(), Vec::new());
    for name in retention::files(dir).map_err(at_dir)? {
        let file = match (names::part_of(&name), &text) {
            (None, _) => name.as_str(),
            (Some(file), Some(text)) => match settle(dir, &name, file, text) {
                Ok(true) => {
                    taken.push(file.to_owned());
                    file
                }
                Ok(false) => continue,
                Err(error) => {
                    eprintln!("pg-keeper-backup: {name}: kept: {error}");
                    continue;
                }
            },
            (Some(_), None) => continue,
        };
        if let Some((seq, stamp)) = names::parse(file) {
            dumps.push((stamp.to_owned(), seq, file.to_owned()));
        }
    }
    if let Some(dump) = cut {
        ledger::end_open_line(dir).map_err(|e| format!("ledger: {e}"))?;
        taken.extend(dump);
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

/// Delete the temporary file `part` of the dump `file`. One that the ledger shows as that
/// tested dump, while no file has its name, is the only copy: the released program wrote the
/// line before the name. It gets the name instead, and the result says so.
fn settle(dir: &Path, part: &str, file: &str, text: &str) -> io::Result<bool> {
    let (part, target) = (dir.join(part), dir.join(file));
    let line = ledger::records(text).filter(|r| r.file == file).last();
    let mut named = false;
    if let Some(line) = line.filter(|r| r.verified == "yes" && !target.exists()) {
        if hashed(&part)?.0 == line.sha256 {
            fs::hard_link(&part, &target)?;
            fs::File::open(dir)?.sync_all()?;
            named = true;
        }
    }
    // A leftover that stays is no reason to lose this run's dump.
    let _ = fs::remove_file(part);
    Ok(named)
}

/// The sha256 and size of a file that exists already.
pub(crate) fn hashed(path: &Path) -> io::Result<(String, u64)> {
    let mut out = ledger::Hashing::new(io::sink());
    io::copy(&mut fs::File::open(path)?, &mut out)?;
    out.finish()
}
