//! What earlier runs left in the backup folder, for a run that holds the run lock.

use crate::pg::Pg;
use crate::{check_dump, copy, ledger, names, retention, Verify};
use std::fs;
use std::io;
use std::path::Path;

/// Remove every temporary file. With `verify`, take each plain dump, oldest first: one without
/// a ledger line is restore-tested and recorded (one that fails is named and stays), and every
/// tested one gets the copies that `registry` names and the ledger does not show. Returns the
/// ledger as it was before, `None` when it cannot be read.
pub(crate) fn left_over(
    pg: &dyn Pg,
    dir: &Path,
    schema: &str,
    now: u64,
    verify: Option<&Verify>,
    registry: Option<&Path>,
) -> Result<Option<String>, String> {
    let at_dir = |e: io::Error| format!("{}: {e}", dir.display());
    let mut dumps = Vec::new();
    for name in retention::files(dir).map_err(at_dir)? {
        if names::is_part(&name) {
            // A leftover that stays is no reason to lose this run's dump.
            let _ = fs::remove_file(dir.join(name));
        } else if let Some((seq, stamp)) = names::parse(&name) {
            dumps.push((stamp.to_owned(), seq, name.clone()));
        }
    }
    dumps.sort();
    // Without the ledger nothing is known to be unrecorded.
    let before = ledger::read(dir).inspect_err(|e| eprintln!("pg-keeper-backup: ledger: {e}"));
    let before = before.ok();
    let (Some(verify), Some(text)) = (verify, &before) else {
        return Ok(before);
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
        }
        if let Some(registry) = registry {
            copy::to_hosts(registry, dir, &entry)
                .map_err(|e| format!("ledger: {e}; copies not recorded"))?;
        }
    }
    Ok(before)
}

/// The sha256 and size of a file that exists already.
pub(crate) fn hashed(path: &Path) -> io::Result<(String, u64)> {
    let mut out = ledger::Hashing::new(io::sink());
    io::copy(&mut fs::File::open(path)?, &mut out)?;
    out.finish()
}
