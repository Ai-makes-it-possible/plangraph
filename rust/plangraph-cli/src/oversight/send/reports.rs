//! Record failures of the notification path without taking ownership of the due lines.
use crate::oversight::{
    config::{Check, RUNNER_PERIOD},
    finding::{one_line, Finding, Severity, Signal},
    inbox::{Reading, Store},
    runner::{blind_check, reading, Runtime},
};
use std::path::Path;

/// File one delivery finding for the role, irrespective of the number of waiting causes.
pub(super) fn report_missing_session(
    store: &Store,
    runtime: &Runtime,
    now: i64,
    error: Option<&String>,
    role: &str,
) -> Result<(), String> {
    let default = Check::meta_blind();
    let blind = blind_check(&runtime.config, &default);
    let signals = error.map(|error| {
        Signal::new(
            "alarm-target",
            Severity::Warn,
            &format!("{role} alarms held: {error}"),
        )
    });
    store.edit(|inbox| {
        let reading = Reading {
            clear_after: 1,
            ..reading(&runtime.host, blind, Some("alarm-target"), now, 0)
        };
        inbox.observe(&reading, signals.into_iter().collect());
        Ok(())
    })
}

/// One finding and one log line for a client that the waiting lines cannot go out with, however
/// many they are; a run with a client that works clears the finding.
pub(super) fn report_client(
    store: &Store,
    runtime: &Runtime,
    now: i64,
    program: &Path,
    why: Option<&str>,
    waiting: &[Finding],
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let summary = match (why, waiting.first()) {
        (Some(why), Some(first)) => {
            let summary = format!(
                "fleet-msg client at {} on {} {why}; {} lines wait",
                program.display(),
                runtime.host,
                waiting.len()
            );
            log(&format!("NOTIFY-FAILED {} {summary}", first.id));
            Some(summary)
        }
        // Nothing to send says nothing about a client that cannot be used.
        (Some(_), None) => return Ok(()),
        (None, _) => None,
    };
    let signal = summary.map(|text| Signal::new("client", Severity::Warn, &one_line(&text, 300)));
    let default = Check::meta_blind();
    let blind = blind_check(&runtime.config, &default);
    store.edit(|inbox| {
        let reading = Reading {
            clear_after: 1,
            ..reading(&runtime.host, blind, Some("client"), now, 0)
        };
        inbox.observe(&reading, signal.into_iter().collect());
        Ok(())
    })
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
