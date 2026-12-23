//! Scheduled keeper schema dump with retention, a ledger and a restore test.
//!
//! `dump` writes `keeper-schema-seq<SEQ>-<stamp>.dump` (mode 0600) and appends one ledger
//! line (seq, size, sha256). A dump that passed its restore test is followed by copies to the
//! other hosts ([`copy`], with `--copy`) and by retention ([`retention`]). `restore-test` refuses any
//! dump below [`names::MIN_SEQ`] (D-5796), lists the dump and loads it into a scratch
//! database, which is dropped again. The live schema is only ever read.

pub mod copy;
pub mod docker;
pub mod ledger;
pub mod names;
pub mod pg;
mod resume;
pub mod retention;

use pg::{check_ident, count_tables, Pg};
use pg_worker_core::run::record_io::ensure_private_dir;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

pub const KEEP: usize = 14;
/// The file in the backup folder whose lock a dump run holds from its start to its end.
pub const LOCK_NAME: &str = ".keeper-backup.lock";

pub struct DumpOutcome {
    pub entry: ledger::Entry,
    pub pruned: Vec<String>,
}

/// Restore-test settings for a dump run: the seq floor and an optional table count.
/// Without `tables` the run expects the count it read from the live catalog together
/// with the dump's seq.
pub struct Verify {
    pub tables: Option<usize>,
    pub min_seq: u64,
}

/// One dump run without copies: [`publish_dump`], then [`prune_dumps`].
pub fn run_dump(
    pg: &dyn Pg,
    dir: &Path,
    schema: &str,
    keep: usize,
    now: u64,
    verify: Option<&Verify>,
) -> Result<DumpOutcome, String> {
    let entry = publish_dump(pg, dir, schema, now, verify, None)?;
    let pruned = prune_dumps(dir, &entry, keep).map_err(|e| e.to_string())?;
    Ok(DumpOutcome { entry, pruned })
}

/// Retention in the backup folder: only after a passed restore test does a dump go.
pub fn prune_dumps(dir: &Path, entry: &ledger::Entry, keep: usize) -> io::Result<Vec<String>> {
    if entry.verified == "yes" {
        retention::prune(dir, keep)
    } else {
        retention::prune_unverified(dir)
    }
}

/// Dump, restore test, publish, ledger line, for a caller that holds the lock on
/// [`LOCK_NAME`]; what earlier runs left is taken up first. The dump is written to a `.part`
/// file that is verified (with `verify`) before it gets a name, so the name alone says what it is:
///
/// * passed: `<name>.dump`;
/// * no verification asked: `<name>.skipped.dump`, which nothing counts as a backup;
/// * failed: `<name>.dump.unverified`, a `verified=no` line, the oldest `.unverified` beyond
///   the cap pruned, verified dumps untouched, and the run fails.
///
/// A name is given by hard link, which refuses to overwrite. An archive of this minute that
/// holds the same bytes and no earlier run had recorded is taken as it is, with one ledger
/// line. `copies` is the hosts registry and the retention days for what earlier runs left.
pub fn publish_dump(
    pg: &dyn Pg,
    dir: &Path,
    schema: &str,
    now: u64,
    verify: Option<&Verify>,
    copies: Option<(&Path, usize)>,
) -> Result<ledger::Entry, String> {
    check_ident(schema)?;
    ensure_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let taken = resume::left_over(pg, dir, schema, now, verify, copies)?;
    let live = pg.live_state(schema)?;
    let seq = live.seq;
    let name = names::dump_name(seq, now);
    let part = dir.join(names::part_name(&name));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)
        .map_err(|e| format!("{}: {e}", part.display()))?;
    let mut out = ledger::Hashing::new(file);
    let result = pg
        .dump(schema, &mut out)
        .and_then(|()| out.finish().map_err(|e| e.to_string()));
    let outcome = match result {
        Ok((_, 0)) => Err("pg_dump wrote nothing".to_owned()),
        Ok((sha256, size)) => publish(
            pg,
            dir,
            &part,
            &name,
            seq,
            now,
            (sha256, size),
            schema,
            verify,
            live.tables,
            &taken,
        ),
        Err(error) => Err(error),
    };
    let _ = fs::remove_file(&part);
    let (entry, failure) = outcome?;
    if let Some(error) = failure {
        // Quarantine only: verified backups are never pruned for a bad dump.
        let _ = retention::prune_unverified(dir);
        return Err(format!(
            "restore test failed, dump kept as {}: {error}",
            entry.file
        ));
    }
    Ok(entry)
}

type Published = (ledger::Entry, Option<String>);

/// Restore-test the `.part` file (with `verify`), give it its name and record it.
#[allow(clippy::too_many_arguments)]
fn publish(
    pg: &dyn Pg,
    dir: &Path,
    part: &Path,
    name: &str,
    seq: u64,
    now: u64,
    (sha256, size): (String, u64),
    schema: &str,
    verify: Option<&Verify>,
    live_tables: usize,
    taken: &[String],
) -> Result<Published, String> {
    fs::File::open(part)
        .and_then(|f| f.sync_all())
        .and_then(|()| fs::set_permissions(part, fs::Permissions::from_mode(0o600)))
        .map_err(|e| e.to_string())?;
    let failure = match verify {
        Some(v) => check_dump(
            pg,
            part,
            name,
            seq,
            schema,
            Some(v.tables.unwrap_or(live_tables)),
            v.min_seq,
        )
        .err(),
        None => None,
    };
    let verified = match (verify, &failure) {
        (None, _) => "skipped",
        (Some(_), None) => "yes",
        (Some(_), Some(_)) => "no",
    };
    let file = match verified {
        "yes" => name.to_owned(),
        "skipped" => names::skipped(name),
        _ => format!("{name}{}", names::UNVERIFIED),
    };
    let target = dir.join(&file);
    let entry = ledger::Entry {
        stamp: names::stamp(now),
        seq,
        size,
        sha256,
        file,
        verified,
    };
    // Read now, so that a line this run has written already counts.
    let unrecorded =
        ledger::read(dir).is_ok_and(|text| ledger::records(&text).all(|r| r.file != entry.file));
    let (taken, there) = (taken.contains(&entry.file), target.exists());
    if !there {
        fs::hard_link(part, &target).map_err(|e| format!("{}: {e}", target.display()))?;
    } else if verified == "no"
        || !(unrecorded || taken)
        || !resume::hashed(&target).is_ok_and(|(sha256, _)| sha256 == entry.sha256)
    {
        return Err(format!(
            "{}: a dump of seq {seq} already exists for this minute",
            target.display()
        ));
    }
    fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    // A line that was here without its file says nothing about the archive just linked.
    if !(there && taken) {
        ledger::append(dir, &entry)
            .map_err(|e| format!("ledger: {e}; {} has no ledger line", entry.file))?;
    }
    Ok((entry, failure))
}

#[derive(Debug)]
pub struct RestoreReport {
    pub seq: u64,
    pub tables: usize,
}

/// Refuse a dump older than `min_seq`; list it; load it into a scratch database.
/// `expected_tables` of `None` reads the live catalog's table count (read-only), after
/// the seq floor has refused an old dump.
pub fn restore_test(
    pg: &dyn Pg,
    dump: &Path,
    schema: &str,
    expected_tables: Option<usize>,
    min_seq: u64,
) -> Result<RestoreReport, String> {
    check_ident(schema)?;
    let name = dump
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("dump name")?;
    let (seq, _) =
        names::parse_any(name).ok_or_else(|| format!("{name}: not a keeper schema dump name"))?;
    check_dump(pg, dump, name, seq, schema, expected_tables, min_seq)
}

/// The restore test of the file `dump`, labelled `name` and claimed to hold state `seq`.
fn check_dump(
    pg: &dyn Pg,
    dump: &Path,
    name: &str,
    seq: u64,
    schema: &str,
    expected_tables: Option<usize>,
    min_seq: u64,
) -> Result<RestoreReport, String> {
    if seq < min_seq {
        return Err(format!("{name}: seq {seq} is older than {min_seq}; keeper state that old is never restored (D-5796)"));
    }
    let expected_tables = match expected_tables {
        Some(n) => n,
        None => pg.live_state(schema)?.tables,
    };
    let tables = count_tables(&pg.list(dump)?, schema);
    if tables != expected_tables {
        return Err(format!(
            "{name}: listing has {tables} tables, expected {expected_tables}"
        ));
    }
    let archived_seq = pg.archive_seq(dump, schema)?;
    if archived_seq < seq.max(min_seq) {
        return Err(format!(
            "{name}: archive max seq {archived_seq} is below the dump name's seq {seq}"
        ));
    }
    let scratch = format!("pgkb_scratch_{seq}_{}", std::process::id());
    // Only a database this run created is ever dropped: a name collision fails here.
    pg.create_scratch(&scratch)?;
    let loaded = pg
        .load_scratch(dump, &scratch)
        .and_then(|()| pg.verify_scratch(dump, &scratch, schema));
    let dropped = pg.drop_scratch(&scratch);
    let state = loaded?;
    dropped?;
    if state.tables != expected_tables {
        return Err(format!(
            "{name}: scratch holds {} tables, expected {expected_tables}",
            state.tables
        ));
    }
    if state.max_seq != archived_seq {
        return Err(format!(
            "{name}: scratch max seq {} differs from archive max seq {archived_seq}",
            state.max_seq
        ));
    }
    Ok(RestoreReport {
        seq: state.max_seq,
        tables: state.tables,
    })
}
