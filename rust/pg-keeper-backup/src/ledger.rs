//! One ledger line per dump: `<stamp> seq=<n> size=<bytes> sha256=<hex> verified=<yes|no|skipped> file=<name>`,
//! and after it one line naming the copy hosts (see [`crate::copy`]).

use crate::names;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::Path;

pub const LEDGER_NAME: &str = "keeper-schema-ledger.txt";

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub stamp: String,
    pub seq: u64,
    pub size: u64,
    pub sha256: String,
    pub file: String,
    /// `yes` (restore test passed), `no` (it failed) or `skipped`.
    pub verified: &'static str,
}

impl Entry {
    pub fn line(&self) -> String {
        format!(
            "{} seq={} size={} sha256={} verified={} file={}",
            self.stamp, self.seq, self.size, self.sha256, self.verified, self.file
        )
    }
}

/// A writer that hashes and counts what passes through it.
pub struct Hashing<W: Write> {
    inner: W,
    hash: Sha256,
    pub size: u64,
}

impl<W: Write> Hashing<W> {
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            hash: Sha256::new(),
            size: 0,
        }
    }

    pub fn finish(mut self) -> io::Result<(String, u64)> {
        self.inner.flush()?;
        let digest = self.hash.finalize();
        Ok((
            digest.iter().map(|b| format!("{b:02x}")).collect(),
            self.size,
        ))
    }
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(&buf[..n]);
        self.size += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Append the line of a published archive and make it durable (file and directory entry
/// fsynced); the ledger is created with mode 0600.
pub fn append(dir: &Path, entry: &Entry) -> io::Result<()> {
    append_line(dir, &entry.line())
}

/// [`append`] for a line that is already formatted.
pub fn append_line(dir: &Path, line: &str) -> io::Result<()> {
    write(dir, &format!("{line}\n"))
}

/// A last line that is a whole record, of a dump or of its copies, and lacks only its newline:
/// the append was cut there. It gets the newline in `text`, and so counts; [`end_open_line`]
/// writes it. `Some` holds the file of a dump record. A record cut anywhere else stays none.
pub(crate) fn count_cut_record(text: &mut String) -> Option<Option<String>> {
    let last = text.rsplit('\n').next().unwrap_or_default();
    let dump = records(&format!("{last}\n"))
        .next()
        .map(|record| record.file.to_owned());
    let whole = match (&dump, &last.split(' ').collect::<Vec<_>>()[..]) {
        (Some(_), [_, seq, _, sha256, ..]) => has_values(seq, sha256),
        _ => is_copy_record(last),
    };
    if !whole {
        return None;
    }
    text.push('\n');
    Some(dump)
}

/// Whether the `seq=` field of a record holds a number and its `sha256=` field a whole digest.
fn has_values(seq: &str, sha256: &str) -> bool {
    let number = seq.strip_prefix("seq=").map(str::parse::<u64>);
    let digest = sha256.strip_prefix("sha256=");
    matches!(number, Some(Ok(_)))
        && digest.is_some_and(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether `line` is a whole record of the copies of a dump.
fn is_copy_record(line: &str) -> bool {
    let fields: Vec<_> = line.split(' ').collect();
    let [stamp, seq, sha256, copied, failed, file] = fields[..] else {
        return false;
    };
    names::unix_secs(stamp).is_some()
        && has_values(seq, sha256)
        && copied.starts_with("copied=")
        && failed.starts_with("failed=")
        && file
            .strip_prefix("file=")
            .is_some_and(|f| names::parse(f).is_some())
}

/// End a last line that was left open.
pub(crate) fn end_open_line(dir: &Path) -> io::Result<()> {
    write(dir, "")
}

/// Write `text` after the last line, which is ended first, and make it durable.
fn write(dir: &Path, text: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .mode(0o600)
        .open(dir.join(LEDGER_NAME))?;
    let len = file.metadata()?.len();
    let mut last = *b"\n";
    if len > 0 {
        file.read_exact_at(&mut last, len - 1)?;
    }
    // A run that was interrupted may have left its line open.
    let ended = if last == *b"\n" { "" } else { "\n" };
    file.write_all(format!("{ended}{text}").as_bytes())?;
    file.sync_all()?;
    File::open(dir)?.sync_all()
}

/// The ledger of `dir`, empty when there is none yet. A read error is not an empty ledger.
pub fn read(dir: &Path) -> io::Result<String> {
    match std::fs::read(dir.join(LEDGER_NAME)) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

/// One dump record of the ledger.
pub struct Record<'a> {
    pub at: u64,
    pub sha256: &'a str,
    pub verified: &'a str,
    pub file: &'a str,
}

/// The dump records: whole lines that hold exactly one, with a full file name that their
/// result can have.
pub fn records(text: &str) -> impl Iterator<Item = Record<'_>> {
    text.split_inclusive('\n').filter_map(|line| {
        let fields: Vec<_> = line.strip_suffix('\n')?.split(' ').collect();
        let [stamp, seq, size, sha256, verified, file] = fields[..] else {
            return None;
        };
        let keyed = seq.starts_with("seq=") && size.starts_with("size=");
        let verified = verified.strip_prefix("verified=")?;
        Some(Record {
            at: names::unix_secs(stamp).filter(|_| keyed)?,
            sha256: sha256.strip_prefix("sha256=")?,
            verified,
            file: file
                .strip_prefix("file=")
                .filter(|f| names::is_record(verified, f))?,
        })
    })
}

/// The hosts that the copy lines of `file` name as holding it.
pub fn holders<'a>(text: &'a str, file: &str) -> BTreeSet<&'a str> {
    let end = format!(" file={file}");
    text.split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'))
        .filter(|line| line.ends_with(&end) && is_copy_record(line))
        .filter_map(|line| line.split(' ').find_map(|f| f.strip_prefix("copied=")))
        .flat_map(|hosts| hosts.split(','))
        .collect()
}

/// The unix times of the dumps that passed their restore test.
pub fn passed(text: &str) -> impl Iterator<Item = u64> + '_ {
    records(text)
        .filter(|record| record.verified == "yes")
        .map(|record| record.at)
}

/// The files whose last record says that no restore test ran. Releases without the
/// `.skipped` name published such a dump under a plain one.
pub fn untested(text: &str) -> BTreeSet<&str> {
    let last: BTreeMap<_, _> = records(text).map(|r| (r.file, r.verified)).collect();
    last.into_iter()
        .filter_map(|(file, verified)| (verified == "skipped").then_some(file))
        .collect()
}
