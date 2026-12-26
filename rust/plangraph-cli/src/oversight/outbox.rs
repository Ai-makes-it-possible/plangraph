//! The messages a delivery sends: one for each role and run, for the lines that still wait.
use super::clock::timestamp;
use super::finding::{one_line, Finding};
use super::inbox::Store;
use std::collections::{BTreeMap, BTreeSet};

/// How the error of a client that no send of this run can start begins.
pub(super) const CANNOT_START: &str = "cannot start";

/// A line that waited longer than this when it would first be sent is only counted.
const STALE_SECONDS: i64 = 86_400;

/// The longest message of one role.
const MESSAGE_CHARS: usize = 900;

/// The lines of a run that still wait: their finding is open and not acknowledged.
pub(super) fn live(store: &Store, urgent: &[Finding]) -> Result<Vec<Finding>, String> {
    let inbox = store.read()?;
    let waiting = urgent.iter().filter(|line| inbox.wants(&line.id));
    Ok(waiting.cloned().collect())
}

/// Send each role the one message of its waiting lines. A message that goes out is the receipt
/// of all its lines, one that does not leaves all of them due and is logged once. Returns the
/// receipts that could not be written.
pub(super) fn deliver(
    store: &Store,
    urgent: &[Finding],
    now: i64,
    mut send: impl FnMut(&str, &str) -> Result<(), String>,
    log: &mut dyn FnMut(&str),
) -> Vec<String> {
    let waiting = match live(store, urgent) {
        Ok(waiting) => waiting,
        Err(error) => return vec![format!("inbox: {error}")],
    };
    let recipients: BTreeSet<&String> = waiting.iter().flat_map(|line| &line.to).collect();
    let mut failed = BTreeSet::new();
    let mut unrecorded = Vec::new();
    for role in recipients {
        let lines: Vec<_> = waiting
            .iter()
            .filter(|line| line.to.contains(role))
            .collect();
        if let Err(error) = send(role, &message(role, &lines, now)) {
            // No other send of this run would start either; the caller says so once.
            if error.starts_with(CANNOT_START) {
                break;
            }
            let more = match lines.len() - 1 {
                0 => String::new(),
                count => format!(" (and {count} more lines for {role})"),
            };
            log(&format!("NOTIFY-FAILED {} {error}{more}", lines[0].id));
            failed.extend(lines.iter().map(|line| line.id.clone()));
        }
        let handed: Vec<_> = waiting
            .iter()
            .filter(|line| !failed.contains(&line.id))
            .filter(|line| line.to.iter().max() == Some(role))
            .collect();
        if handed.is_empty() {
            continue;
        }
        let written = store.edit(|inbox| {
            handed.iter().for_each(|line| inbox.handed_over(line));
            Ok(())
        });
        if let Err(error) = written {
            unrecorded.push(format!("{role}: {error}"));
        }
    }
    unrecorded
}

/// Whether a line is too old to be sent as news.
fn stale(line: &Finding, now: i64) -> bool {
    now.saturating_sub(line.waiting_since()) > STALE_SECONDS
}

/// The one message of a role: its line as it is when that is the only one, else each check with
/// its number, its oldest and newest time, and the command that lists the lines.
fn message(role: &str, lines: &[&Finding], now: i64) -> String {
    if let [line] = lines {
        if !stale(line, now) {
            let text = format!("URGENT {} {} {}", line.id, line.check, line.summary);
            return one_line(&text, 300);
        }
    }
    let mut checks = BTreeMap::<&str, Vec<&Finding>>::new();
    for line in lines {
        checks.entry(&line.check).or_default().push(line);
    }
    let parts: Vec<_> = checks
        .iter()
        .map(|(check, lines)| part(check, lines, now))
        .collect();
    let text = format!(
        "URGENT {} waiting; list: plangraph oversight inbox --role {role} --open --actionable; {}",
        counted(lines.len()),
        parts.join("; ")
    );
    one_line(&text, MESSAGE_CHARS)
}

/// What a message says about the lines of one check.
fn part(check: &str, lines: &[&Finding], now: i64) -> String {
    let old = lines.iter().filter(|line| stale(line, now)).count();
    if let ([line], 0) = (lines, old) {
        return format!("{check} {}: {}", line.id, one_line(&line.summary, 200));
    }
    let times = || lines.iter().map(|line| line.waiting_since());
    let stamp = |at: Option<i64>| {
        timestamp(at.unwrap_or(now))
            .format("%Y-%m-%dT%H:%MZ")
            .to_string()
    };
    let mut text = format!(
        "{check} {}, oldest {}, newest {}",
        counted(lines.len()),
        stamp(times().min()),
        stamp(times().max())
    );
    if old > 0 {
        text.push_str(&format!(", {old} older than a day not sent"));
    }
    text
}

/// `1 line`, `2 lines`.
fn counted(lines: usize) -> String {
    format!("{lines} line{}", if lines == 1 { "" } else { "s" })
}

#[cfg(all(test, unix))]
#[path = "outbox_tests.rs"]
mod tests;
