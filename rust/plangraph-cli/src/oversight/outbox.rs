//! Summarize the lines that still wait and record receipts for the lines covered by a send.
use super::clock::timestamp;
use super::finding::{one_line, Finding};
use super::inbox::Store;
use std::collections::{BTreeMap, BTreeSet};

/// How the error of a client that no send of this run can start begins.
pub(super) const CANNOT_START: &str = "cannot start";

/// The resolver already reported the absence of a live target.
pub(super) const NO_SESSION: &str = "no live alarm target";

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

/// No complete send slot remains in this invocation.
pub(super) const DEFERRED: &str = "no time left to send in this run";

/// Send one summary per role and cause, leaving every line without a receipt due.
/// Return the receipts that could not be written.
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
    'recipients: for role in recipients {
        let mut causes = BTreeMap::<(&str, &str), Vec<&Finding>>::new();
        for line in waiting.iter().filter(|line| line.to.contains(role)) {
            let reason = line.evidence["cause"]
                .as_str()
                .or_else(|| line.evidence["reason"].as_str())
                .unwrap_or_default();
            causes.entry((&line.check, reason)).or_default().push(line);
        }
        for ((check, reason), lines) in causes {
            let cause = if reason.is_empty() {
                check.to_owned()
            } else {
                format!(
                    "{check}: {}",
                    one_line(&pg_worker_core::redact::redact(reason), 200)
                )
            };
            if let Err(error) = send(role, &message(role, &cause, &lines, now)) {
                if error.starts_with(CANNOT_START) || error == DEFERRED {
                    break 'recipients;
                }
                if error != NO_SESSION {
                    log(&format!(
                        "NOTIFY-FAILED {} {error} ({} for {role})",
                        lines[0].id,
                        counted(lines.len())
                    ));
                }
                failed.extend(lines.iter().map(|line| line.id.clone()));
                continue;
            }
            let handed: Vec<_> = lines
                .into_iter()
                .filter(|line| !failed.contains(&line.id) && line.to.iter().max() == Some(role))
                .collect();
            if !handed.is_empty() {
                let written = store.edit(|inbox| {
                    handed.iter().for_each(|line| inbox.handed_over(line));
                    Ok(())
                });
                if let Err(error) = written {
                    unrecorded.push(format!("{role}: {error}"));
                }
            }
        }
    }
    unrecorded
}

/// Whether a line is too old to be sent as news.
fn stale(line: &Finding, now: i64) -> bool {
    now.saturating_sub(line.waiting_since()) > STALE_SECONDS
}

/// Describe one cause with the age range of its waiting lines and a link back to the inbox.
fn message(role: &str, cause: &str, lines: &[&Finding], now: i64) -> String {
    if let [line] = lines {
        if !stale(line, now) {
            let detail = format!("URGENT {} {} {}", line.id, line.check, line.summary);
            if line.waiting_since() >= now {
                return one_line(&detail, 300);
            }
            let stats = part(cause, lines, now);
            return one_line(&format!("{detail} | {stats}"), MESSAGE_CHARS);
        }
    }
    let summary = part(cause, lines, now);
    let text = format!(
        "URGENT {summary}; list: plangraph oversight inbox --role {role} --open --actionable"
    );
    one_line(&text, MESSAGE_CHARS)
}

/// Count waiting lines and report their oldest and newest times.
fn part(cause: &str, lines: &[&Finding], now: i64) -> String {
    let old = lines.iter().filter(|line| stale(line, now)).count();
    let times = || lines.iter().map(|line| line.waiting_since());
    let stamp = |at: Option<i64>| {
        timestamp(at.unwrap_or(now))
            .format("%Y-%m-%dT%H:%MZ")
            .to_string()
    };
    let mut text = format!(
        "{cause} {}, oldest {}, newest {}",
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
