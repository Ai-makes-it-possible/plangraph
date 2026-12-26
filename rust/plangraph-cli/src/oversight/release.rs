//! Host release and profile observations for the attended inbox.
use super::finding::{Severity, Signal};
use super::{inbox, inbox::ObservationError, Clock, Store, SystemClock};
use std::path::Path;
use std::time::Duration;

const HOST_SYNC_WAIT: Duration = Duration::from_secs(10);
const ATTENDED: &str = "attended-impl";

/// Deliver one release finding per host, revision and step, counting repeat observations.
pub(crate) fn release_failure(
    home: &Path,
    host: &str,
    sha: &str,
    step: &str,
    error: &str,
) -> Result<(), ObservationError> {
    let subject = format!("{sha}:{step}");
    let mut signal = Signal::new(&subject, Severity::Warn, &format!("{sha} {step}: {error}"));
    signal.evidence = serde_json::json!({"host": host, "sha": sha, "step": step, "error": error});
    release_observation(home, host, "host-sync", vec![signal], false, true)
}

/// Keep one finding per host while what is installed is not what runs.
#[cfg(target_os = "linux")]
pub(crate) fn installed_live(
    home: &Path,
    host: &str,
    sha: &str,
    error: Option<&str>,
) -> Result<(), ObservationError> {
    let signals = error
        .map(|error| {
            let mut signal = Signal::new("installed-not-live", Severity::Warn, error);
            signal.evidence = serde_json::json!({"host": host, "sha": sha, "error": error});
            signal
        })
        .into_iter()
        .collect();
    release_observation(
        home,
        host,
        "host-sync.installed-not-live",
        signals,
        true,
        true,
    )
}

/// Keep one finding per host and step of the ready-built programs while that step fails.
pub(crate) fn release_set(
    home: &Path,
    host: &str,
    step: &str,
    sha: &str,
    error: Option<&str>,
) -> Result<(), ObservationError> {
    let signals = error
        .map(|error| {
            let mut signal = Signal::new(step, Severity::Warn, error);
            signal.evidence =
                serde_json::json!({"host": host, "sha": sha, "step": step, "error": error});
            signal
        })
        .into_iter()
        .collect();
    release_observation(
        home,
        host,
        &format!("host-sync.{step}"),
        signals,
        true,
        true,
    )
}

/// Find a release-set observation that was published while its local marker was unavailable.
pub(crate) fn release_set_open(
    home: &Path,
    host: &str,
    step: &str,
) -> Result<bool, ObservationError> {
    release_store(home)
        .has_open_check(ATTENDED, host, &format!("host-sync.{step}"))
        .map_err(ObservationError::from)
}

/// Close release failure findings and close any prior reader finding on verified readback.
pub(crate) fn release_recovered(
    home: &Path,
    host: &str,
    reader_current: bool,
    sha: &str,
    recovered_units: &[String],
) -> Result<(), ObservationError> {
    let signals = recovered_units
        .iter()
        .map(|unit| {
            let unit = pg_worker_core::redact::redact(unit);
            let mut signal = Signal::new(
                &format!("{sha}:unit-recovered:{unit}"),
                Severity::Warn,
                &format!("{unit} recovered on its single rerun"),
            );
            signal.evidence = serde_json::json!({"host":host,"sha":sha,"unit":unit});
            signal
        })
        .collect();
    release_observation(home, host, "host-sync", signals, true, true)?;
    if reader_current {
        release_observation(
            home,
            host,
            "host-sync.process-reader",
            Vec::new(),
            true,
            true,
        )?;
    }
    Ok(())
}

/// Publish worker profile drift without fencing an otherwise healthy binary release.
pub(crate) fn host_profile_observation(
    home: &Path,
    host: &str,
    findings: Vec<String>,
) -> Result<(), ObservationError> {
    let signals = findings
        .into_iter()
        .map(|message| {
            use sha2::{Digest, Sha256};
            let subject = format!("profile:{:x}", Sha256::digest(message.as_bytes()));
            Signal::new(&subject, Severity::Warn, &message)
        })
        .collect();
    release_observation(home, host, "host-profile", signals, true, false)
}

/// Evidence for one exact candidate and unit, independently of the release-health rows.
pub(crate) struct ReprobeObservation {
    candidate: String,
    unit: String,
    message: Option<String>,
}

impl ReprobeObservation {
    /// Keep an unresolved row with a sanitized diagnostic.
    pub(crate) fn unverified(candidate: &str, unit: &str, reason: &str) -> Self {
        let unit = pg_worker_core::redact::redact(unit);
        Self {
            candidate: candidate.into(),
            message: Some(format!(
                "NOT VERIFIED {unit}: {}",
                pg_worker_core::redact::redact(reason)
            )),
            unit,
        }
    }

    /// Clear the scoped row on verified recovery.
    pub(crate) fn recovered(candidate: &str, unit: &str) -> Self {
        Self {
            candidate: candidate.into(),
            unit: pg_worker_core::redact::redact(unit),
            message: None,
        }
    }

    /// Replace the unresolved row with a verified post-activation health failure.
    pub(crate) fn failed(candidate: &str, unit: &str) -> Self {
        let unit = pg_worker_core::redact::redact(unit);
        Self {
            candidate: candidate.into(),
            message: Some(format!("{unit} failed after release activation")),
            unit,
        }
    }
}

/// Apply the whole re-probe batch in one budgeted edit with a separate scope for every row.
pub(crate) fn release_reprobe(
    home: &Path,
    host: &str,
    results: &[ReprobeObservation],
) -> Result<(), ObservationError> {
    let store = release_store(home);
    store.edit_for(HOST_SYNC_WAIT, |inbox| {
        let now = SystemClock.now();
        let to = &[ATTENDED.into()];
        for result in results {
            let selector = format!(
                "host-sync.unit-reprobe:{}:{}",
                result.candidate, result.unit
            );
            let reading = inbox::Reading {
                host,
                check: "host-sync.unit-reprobe",
                probe: Some(&selector),
                dedup: "<host>:<check>:<normalized reason>",
                to,
                now,
                period: 0,
                clear_after: 1,
            };
            let signals = result
                .message
                .iter()
                .map(|message| {
                    let mut signal = Signal::new(&result.unit, Severity::Warn, message);
                    signal.evidence =
                        serde_json::json!({"host":host,"sha":result.candidate,"unit":result.unit});
                    signal
                })
                .collect();
            inbox.observe_with_coverage(&reading, signals, true);
        }
        Ok(())
    })
}

/// Keep one finding per destination while an alarm of the live page cannot be delivered there.
pub(crate) fn live_page_alarm(
    home: &Path,
    env: &std::collections::BTreeMap<String, String>,
    destination: &str,
    undelivered: Option<&str>,
) -> Result<(), String> {
    let host = ["PLANGRAPH_HOST_NAME", "HOSTNAME"]
        .into_iter()
        .filter_map(|name| env.get(name))
        .find(|host| super::config::valid_id(host))
        .map_or("local", String::as_str);
    let signals = undelivered
        .map(|alarm| {
            let alarm = pg_worker_core::redact::redact(alarm);
            let text = format!("live-page alarm not delivered by {destination}: {alarm}");
            let mut signal = Signal::new(destination, Severity::Warn, &text);
            signal.evidence = serde_json::json!({"destination": destination, "alarm": alarm});
            signal
        })
        .into_iter()
        .collect();
    let check = format!("live-page.{destination}");
    release_observation(home, host, &check, signals, true, false).map_err(|error| error.to_string())
}

/// The release observations live in the oversight inbox even when rollout uses XDG state.
fn release_store(home: &Path) -> Store {
    Store::new(&home.join(".local/state/plangraph/oversight"))
}

/// Apply a release observation through the shared finding lifecycle.
fn release_observation(
    home: &Path,
    host: &str,
    check: &str,
    signals: Vec<Signal>,
    complete: bool,
    host_sync: bool,
) -> Result<(), ObservationError> {
    let store = release_store(home);
    let reading = inbox::Reading {
        host,
        check,
        probe: None,
        dedup: "<host>:<check>:<normalized reason>",
        to: &[ATTENDED.into()],
        now: SystemClock.now(),
        period: 0,
        clear_after: 1,
    };
    let edit = |inbox: &mut inbox::Inbox| {
        inbox.observe_with_coverage(&reading, signals, complete);
        Ok(())
    };
    if host_sync {
        store.edit_for(HOST_SYNC_WAIT, edit)
    } else {
        store.observe(edit)
    }
}
