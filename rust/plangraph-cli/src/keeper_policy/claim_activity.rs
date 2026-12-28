//! Interpret claim work and renewal observations from the Keeper ledger.
use chrono::DateTime;
use serde::Deserialize;

pub(super) const ALERT_SECONDS: i64 = 2 * 3600;
pub(super) const RELEASE_SECONDS: i64 = 6 * 3600;

#[derive(Debug, Deserialize)]
pub(super) struct Claim {
    pub key: String,
    pub project: String,
    pub track: Option<String>,
    pub state: String,
    pub epoch: i64,
    pub claimed_by: Option<String>,
    pub delegate: Option<String>,
    pub lease_until: Option<String>,
    pub priority: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Activity {
    pub episode_seq: i64,
    pub work_seq: i64,
    pub acquired: i64,
    pub last_work: i64,
    pub renewed: bool,
}

/// Decode a Keeper UTC timestamp. Incomplete timestamps are ineligible for release.
pub(super) fn seconds(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.timestamp())
}

/// Read the fields of an idle-claim hold with the decision cell's Markdown wrappers removed.
pub(super) fn hold_fields(cell: &str) -> Option<impl Iterator<Item = &str>> {
    let mut fields = cell
        .trim()
        .trim_matches(['`', '*', '_'])
        .split_whitespace()
        .map(|part| part.trim_matches(['`', '*']));
    (fields.next() == Some("HOLD") && fields.next() == Some("idle-claim")).then_some(fields)
}

impl Claim {
    /// A watchdog can act only on a still-live claim of the observed epoch.
    pub(super) fn live(&self, now: i64) -> bool {
        self.state == "claimed"
            && self.claimed_by.is_some()
            && self
                .lease_until
                .as_deref()
                .and_then(seconds)
                .is_some_and(|until| until > now)
    }

    /// Release is confined to stored priorities nine and ten.
    pub(super) fn high_priority(&self) -> bool {
        matches!(self.priority, 9 | 10)
    }
}

impl Activity {
    /// Successful renewal and actual work are independent observations.
    pub(super) fn idle(self, now: i64) -> Option<i64> {
        let elapsed = now.checked_sub(self.last_work)?;
        (self.renewed && self.last_work >= self.acquired && elapsed >= ALERT_SECONDS)
            .then_some(elapsed)
    }
}
