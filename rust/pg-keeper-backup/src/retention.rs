//! Retention: the newest dump of each of the newest N days and of the newest
//! [`KEEP_WEEKS`] weeks stays. [`doomed`] is the one rule for the backup folder and for
//! every copy host. Only names that fully match the dump pattern are ever considered, so a
//! dump made without the restore test (`.skipped.dump`) neither counts nor goes.
//! Dumps that failed their restore test (`<name>.unverified`) never count; the newest
//! [`KEEP_UNVERIFIED`] stay for diagnosis.

use crate::{ledger, names};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

pub const KEEP_UNVERIFIED: usize = 3;
pub const KEEP_WEEKS: usize = 8;

/// The dump names to delete when the newest `days` days are kept, oldest first.
pub fn doomed(names_in_dir: &[String], days: usize) -> Vec<String> {
    let mut dumps: Vec<_> = names_in_dir
        .iter()
        .filter_map(|name| {
            let (seq, stamp) = names::parse(name)?;
            // Weeks start on Monday; day 0 of the epoch was a Thursday.
            let week = (names::unix_secs(stamp)? / 86_400 + 3) / 7;
            Some((stamp, seq, week, name))
        })
        .collect();
    dumps.sort_by(|a, b| b.cmp(a));
    let (mut seen_days, mut seen_weeks) = (BTreeSet::new(), BTreeSet::new());
    let mut doomed = Vec::new();
    for (stamp, _, week, name) in dumps {
        let daily = seen_days.insert(&stamp[..8]) && seen_days.len() <= days;
        let weekly = seen_weeks.insert(week) && seen_weeks.len() <= KEEP_WEEKS;
        if !daily && !weekly {
            doomed.push(name.clone());
        }
    }
    doomed.reverse();
    doomed
}

/// The quarantined dumps beyond [`KEEP_UNVERIFIED`], oldest first.
fn doomed_unverified(names_in_dir: &[String]) -> Vec<String> {
    let mut found: Vec<_> = names_in_dir
        .iter()
        .filter_map(|n| {
            let (seq, stamp) = names::parse(n.strip_suffix(names::UNVERIFIED)?)?;
            Some((stamp, seq, n))
        })
        .collect();
    found.sort();
    let drop = found.len().saturating_sub(KEEP_UNVERIFIED);
    found
        .into_iter()
        .take(drop)
        .map(|(_, _, n)| n.clone())
        .collect()
}

/// Everything to delete from the backup folder: old dumps and old quarantined ones.
pub fn plan(names_in_dir: &[String], days: usize) -> Vec<String> {
    let mut all = doomed(names_in_dir, days);
    all.extend(doomed_unverified(names_in_dir));
    all
}

/// The names of the regular files in `dir`.
pub(crate) fn files(dir: &Path) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            if let Some(name) = entry.file_name().to_str() {
                found.push(name.to_owned());
            }
        }
    }
    Ok(found)
}

fn remove(dir: &Path, doomed: Vec<String>) -> io::Result<Vec<String>> {
    for name in &doomed {
        match fs::remove_file(dir.join(name)) {
            // A file that another run removed first is gone, which is what was asked.
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(doomed)
}

/// Delete the planned files from `dir`; returns the deleted names. A dump that the ledger
/// shows as untested neither counts nor goes, whatever its name.
pub fn prune(dir: &Path, days: usize) -> io::Result<Vec<String>> {
    let text = ledger::read(dir)?;
    let untested = ledger::untested(&text);
    let mut names = files(dir)?;
    names.retain(|name| !untested.contains(name.as_str()));
    remove(dir, plan(&names, days))
}

/// Delete only old quarantined dumps: the run has no verified dump, so no dump goes.
pub fn prune_unverified(dir: &Path) -> io::Result<Vec<String>> {
    remove(dir, doomed_unverified(&files(dir)?))
}
