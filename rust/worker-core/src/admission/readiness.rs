use super::{reading::age, RunClass};
use crate::run::record_file::{read_json, ReadError};
use chrono::{DateTime, FixedOffset, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

// Keep the existing host-ready cache limit. The sweep wait and publication interval
// add up to 60 s + 60 s = 120 s, before allowing time for the sweep and copy.
const HOST_READY_MAX_AGE_S: u64 = 600;
const LIVE_READY_MAX_AGE_S: u64 = 300;

/// Check the original sweep time in a published placement request.
pub fn host_ready_age(now: u64, checked_at: u64) -> Result<(), String> {
    age(now, checked_at, "readiness", HOST_READY_MAX_AGE_S)
}

/// Why a host-ready report cannot be used as affirmative evidence.
#[derive(Debug, PartialEq, Eq)]
pub enum HostReadyError {
    WrongHost,
    InvalidTime,
    Future,
    BeforeWindow,
    Stale(i64),
    InvalidVerdict,
    Failed(String),
}

impl std::fmt::Display for HostReadyError {
    /// Keep the sweep's diagnostics in the placement refusal.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongHost => f.write_str("host-ready identity mismatch"),
            Self::InvalidTime => f.write_str("invalid host-ready checked_at"),
            Self::Future => f.write_str("unknown: future readiness"),
            Self::BeforeWindow => f.write_str("host-ready predates the sampling window"),
            Self::Stale(age) => write!(f, "unknown: readiness {age} s old"),
            Self::InvalidVerdict => f.write_str("invalid host-ready verdict"),
            Self::Failed(failures) if failures.is_empty() => f.write_str("failed readiness"),
            Self::Failed(failures) => write!(f, "failed readiness: {failures}"),
        }
    }
}

/// Validate the sweep for the expected host. An hourly sampler can bound its own window.
pub fn check_host_ready(
    row: &Value,
    host: &str,
    now: DateTime<Utc>,
    window_start: Option<i64>,
) -> Result<DateTime<FixedOffset>, HostReadyError> {
    checked_at(row, host, now, window_start, None)
}

/// Read placement capabilities while treating checkout lag as version evidence.
pub(crate) fn placement_capabilities(
    row: &Value,
    host: &str,
    now: DateTime<Utc>,
    live_resources: bool,
) -> Result<Capabilities, HostReadyError> {
    let at = checked_at(row, host, now, None, Some(live_resources))?;
    Ok(Capabilities {
        checked_at: at
            .timestamp()
            .try_into()
            .map_err(|_| HostReadyError::InvalidTime)?,
        checkout_behind_main: row["behind_main"].as_u64(),
        sandbox_ok: row["sandbox_ok"].as_bool(),
        tools_ok: row["tools_ok"].as_bool(),
        tokens_ok: row["tokens_ok"].as_bool(),
        trust_ok: row["trust_ok"].as_bool(),
        keeper_ok: row["keeper_ok"].as_bool(),
        cargo_tools_ok: row["cargo_tools_ok"].as_bool(),
        python_ok: row["python_ok"].as_bool(),
        run_root_ok: row["run_root_ok"].as_bool(),
        target_dir_ok: row["target_dir_ok"].as_bool(),
    })
}

/// Read the host-bound readiness record without using its old resource estimates.
pub(super) fn live_capabilities(
    state: &Path,
    host: &str,
    cargo_tools_ok: Option<bool>,
    now: DateTime<Utc>,
) -> Result<Capabilities, String> {
    let relative = Path::new("host-ready").join(format!("{host}.json"));
    let mut row = match read_json(&state.join(&relative)) {
        Err(ReadError::Missing) => std::env::home_dir().map_or(Err(ReadError::Missing), |home| {
            read_json(&home.join(".local/state/plangraph").join(&relative))
        }),
        result => result,
    }
    .map_err(|error| match error {
        ReadError::Missing => "unknown: missing host-ready report",
        ReadError::Invalid => "unknown: unreadable host-ready report",
    })?;
    // Older live reports used epoch seconds. The minute and hourly sweep
    // readers still require the reported RFC 3339 time.
    if let Some(at) = row["checked_at"]
        .as_i64()
        .and_then(|epoch| DateTime::from_timestamp(epoch, 0))
    {
        row["checked_at"] = Value::String(at.to_rfc3339());
    }
    let mut ready =
        placement_capabilities(&row, host, now, true).map_err(|error| error.to_string())?;
    ready.cargo_tools_ok = cargo_tools_ok.or(ready.cargo_tools_ok);
    ready.fresh(
        now.timestamp()
            .try_into()
            .map_err(|_| "unknown: caller clock")?,
        true,
    )?;
    Ok(ready)
}

/// Validate the report's provenance and verdict before consuming its capabilities.
fn checked_at(
    row: &Value,
    host: &str,
    now: DateTime<Utc>,
    window_start: Option<i64>,
    placement: Option<bool>,
) -> Result<DateTime<FixedOffset>, HostReadyError> {
    use HostReadyError::*;
    if row["host"] != host {
        return Err(WrongHost);
    }
    let checked_at = row["checked_at"]
        .as_str()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .ok_or(InvalidTime)?;
    let age = now.signed_duration_since(checked_at);
    if age < TimeDelta::zero() {
        return Err(Future);
    }
    if window_start.is_some_and(|start| checked_at.timestamp() < start) {
        return Err(BeforeWindow);
    }
    if age > TimeDelta::seconds(HOST_READY_MAX_AGE_S as i64) {
        return Err(Stale(age.num_seconds()));
    }
    match row["ok"].as_bool() {
        Some(true) => Ok(checked_at),
        Some(false) => failed_checks(row, placement).map(|()| checked_at),
        None => Err(InvalidVerdict),
    }
}

/// Preserve blocking failures and recognize the legacy checkout-only refusal.
fn failed_checks(row: &Value, placement: Option<bool>) -> Result<(), HostReadyError> {
    let count = row["behind_main"].as_u64();
    let behind = count
        .filter(|&count| count > 0)
        .map(|count| format!("behind_main: {count} behind"));
    let differing_heads = row["checkout_sha"]
        .as_str()
        .zip(row["main_sha"].as_str())
        .is_some_and(|(checkout, main)| checkout != main);
    let mut ignored_superseded = false;
    let failures: Vec<_> = row["failures"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|failure| {
            let detail = failure
                .as_str()
                .or(placement.map(|_| "invalid readiness failure"))?;
            if placement.is_some()
                && (behind.as_deref() == Some(detail)
                    || detail == "checkout: behind" && count.is_some() && differing_heads
                    || placement == Some(true)
                        && (detail == "memory: below_floor"
                            || detail.starts_with("disk:")
                            || detail.starts_with("disk.mount:")
                            || detail.starts_with("build-target: disk_low:")))
            {
                ignored_superseded = true;
                None
            } else {
                Some(detail)
            }
        })
        .collect();
    if ignored_superseded && failures.is_empty() {
        Ok(())
    } else {
        Err(HostReadyError::Failed(failures.join("; ")))
    }
}

/// Only affirmative, fresh evidence satisfies a required capability.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Capabilities {
    pub checked_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_behind_main: Option<u64>,
    pub sandbox_ok: Option<bool>,
    pub tools_ok: Option<bool>,
    pub tokens_ok: Option<bool>,
    pub trust_ok: Option<bool>,
    pub keeper_ok: Option<bool>,
    pub cargo_tools_ok: Option<bool>,
    pub python_ok: Option<bool>,
    /// The spawn state (run root) accepts a new file.
    pub run_root_ok: Option<bool>,
    /// The Cargo target directory accepts a new file.
    pub target_dir_ok: Option<bool>,
}

impl Capabilities {
    /// Validate the original readiness sweep time independently of the resource reading.
    pub(crate) fn fresh(&self, now: u64, live: bool) -> Result<(), String> {
        if live {
            age(now, self.checked_at, "readiness", LIVE_READY_MAX_AGE_S)
        } else {
            host_ready_age(now, self.checked_at)
        }
    }

    /// Require the fresh affirmative capabilities used by this workload.
    pub(crate) fn require(&self, class: RunClass, now: u64, live: bool) -> Result<(), String> {
        self.fresh(now, live)?;
        let cargo = class.builds() || live && class.needs_cargo();
        for (required, observed, label) in [
            (class.uses_harness(), self.sandbox_ok, "sandbox"),
            (class.uses_harness(), self.tools_ok, "tools"),
            (class.uses_harness(), self.tokens_ok, "tokens"),
            // Hook trust gates runs that edit and run hooks; review and research stay placeable.
            (class.needs_trust(), self.trust_ok, "trust"),
            (true, self.run_root_ok, "run root writable"),
            (cargo, self.target_dir_ok, "cargo target writable"),
            (class.needs_keeper(), self.keeper_ok, "keeper"),
            (cargo, self.cargo_tools_ok, "cargo tools"),
            (
                matches!(class, RunClass::PythonTask | RunClass::PytestShard),
                self.python_ok,
                "python tools",
            ),
        ] {
            if required && observed != Some(true) {
                return Err(format!("{label} capability unavailable"));
            }
        }
        Ok(())
    }
}
