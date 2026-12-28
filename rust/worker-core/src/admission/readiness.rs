use super::{reading::age, RunClass};
use chrono::{DateTime, FixedOffset, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

// Keep the existing host-ready cache limit. The sweep wait and publication interval
// add up to 60 s + 60 s = 120 s, before allowing time for the sweep and copy.
const HOST_READY_MAX_AGE_S: u64 = 600;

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

/// Read the original time for the expected host, even for a failed or expired report.
pub(crate) fn host_ready_time(
    row: &Value,
    host: &str,
) -> Result<DateTime<FixedOffset>, HostReadyError> {
    if row["host"] != host {
        return Err(HostReadyError::WrongHost);
    }
    row["checked_at"]
        .as_str()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .ok_or(HostReadyError::InvalidTime)
}

/// Validate the sweep for the expected host. An hourly sampler can bound its own window.
pub fn check_host_ready(
    row: &Value,
    host: &str,
    now: DateTime<Utc>,
    window_start: Option<i64>,
) -> Result<DateTime<FixedOffset>, HostReadyError> {
    use HostReadyError::*;
    let checked_at = host_ready_time(row, host)?;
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
        Some(false) => Err(Failed(
            row["failures"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("; "),
        )),
        None => Err(InvalidVerdict),
    }
}

/// Only affirmative, fresh evidence satisfies a required capability.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Capabilities {
    pub checked_at: u64,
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
    /// Require the original sweep time and the affirmative capabilities used by this class.
    pub(crate) fn require(&self, class: RunClass, now: u64) -> Result<(), String> {
        host_ready_age(now, self.checked_at)?;
        for (required, observed, label) in [
            (class.uses_harness(), self.sandbox_ok, "sandbox"),
            (class.uses_harness(), self.tools_ok, "tools"),
            (class.uses_harness(), self.tokens_ok, "tokens"),
            // Hook trust gates runs that edit and run hooks; review and research stay placeable.
            (class.needs_trust(), self.trust_ok, "trust"),
            (true, self.run_root_ok, "run root writable"),
            (class.builds(), self.target_dir_ok, "cargo target writable"),
            (class.needs_keeper(), self.keeper_ok, "keeper"),
            (class.builds(), self.cargo_tools_ok, "cargo tools"),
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
