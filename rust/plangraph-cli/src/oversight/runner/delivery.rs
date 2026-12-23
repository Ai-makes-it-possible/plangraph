//! Handing a run's urgent lines over and recording which of them arrived.
use super::{blind_check, reading, Runtime};
use crate::oversight::collect::notify_transitions;
use crate::oversight::config::{Check, RUNNER_PERIOD};
use crate::oversight::finding::{one_line, Finding, Severity, Signal};
use crate::oversight::inbox::Store;
use std::collections::BTreeSet;

/// Hand over the urgent lines of a run, one recipient after the other, and record each line as
/// soon as its last recipient has it. A run that ends or cannot write before that record leaves
/// it due: a line may go out twice, never not at all. The return is the writes that failed.
pub(in crate::oversight) fn deliver(
    store: &Store,
    urgent: &[Finding],
    mut send: impl FnMut(&str, &str) -> Result<(), String>,
) -> Vec<String> {
    let recipients: BTreeSet<&String> = urgent.iter().flat_map(|line| &line.to).collect();
    let mut failed = BTreeSet::new();
    let mut unrecorded = Vec::new();
    for role in recipients {
        let own: Vec<_> = urgent
            .iter()
            .filter(|line| line.to.contains(role))
            .map(|line| Finding {
                to: vec![role.clone()],
                ..line.clone()
            })
            .collect();
        for (id, reason) in notify_transitions(&own, &mut send) {
            eprintln!("NOTIFY-FAILED {id} {reason}");
            failed.insert(id);
        }
        let handed: Vec<_> = urgent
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

/// File the receipts a delivery could not write as a finding of the run; one without any clears it.
pub(in crate::oversight) fn record_unrecorded(
    store: &Store,
    runtime: &Runtime,
    now: i64,
    unrecorded: &[String],
) -> Result<(), String> {
    let default = Check::meta_blind();
    let blind = blind_check(&runtime.config, &default);
    let signals = unrecorded.first().map(|first| {
        let count = unrecorded.len();
        let text = format!("oversight delivery: {count} receipt writes failed, {first}");
        Signal::new("delivery", Severity::Warn, &one_line(&text, 150))
    });
    store.edit(|inbox| {
        let period = RUNNER_PERIOD;
        let reading = reading(&runtime.host, blind, Some("delivery"), now, period);
        let change = inbox.observe(&reading, signals.into_iter().collect());
        // The next run sends it: this one's delivery is over.
        inbox.owe(&change.urgent);
        Ok(())
    })
}
