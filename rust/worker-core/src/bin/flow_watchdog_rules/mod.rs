//! The eight base rules and the two times every alert line carries.

use super::Snapshot;
use chrono::{DateTime, SecondsFormat};
use std::time::{SystemTime, UNIX_EPOCH};

/// Model usage above the daily budget.
pub(super) fn pace(s: &Snapshot) -> bool {
    s.pace > s.budget
}
/// More than one in ten runs failed, infrastructure faults aside.
pub(super) fn ci(s: &Snapshot) -> bool {
    let total = s.ci_total.saturating_sub(s.infra_failed);
    total > 0 && s.ci_failed.saturating_sub(s.infra_failed) as f64 / total as f64 > 0.1
}
/// A review older than a day.
pub(super) fn age(s: &Snapshot) -> bool {
    s.review_age_hours > 24.0
}
/// More than three review rounds.
pub(super) fn rounds(s: &Snapshot) -> bool {
    s.review_rounds > 3
}
/// The critical path idle over twelve hours.
pub(super) fn critical(s: &Snapshot) -> bool {
    s.critical_idle_hours > 12.0
}
/// Runs on the coding host while a worker is idle.
pub(super) fn placement(s: &Snapshot) -> bool {
    s.coding_vm_runs > 0 && s.worker_idle
}
/// A host or unit behind.
pub(super) fn drift(s: &Snapshot) -> bool {
    s.host_drift
}
/// Fewer items closed than the day before.
pub(super) fn closes(s: &Snapshot) -> bool {
    s.closes_recent < s.closes_previous
}
/// The names of the base rules that fire.
pub(super) fn findings(s: &Snapshot) -> Vec<&'static str> {
    type Check = (&'static str, fn(&Snapshot) -> bool);
    let checks: [Check; 8] = [
        ("claude-pace", pace),
        ("ci-fail-rate", ci),
        ("review-age", age),
        ("review-rounds", rounds),
        ("critical-path-idle", critical),
        ("placement", placement),
        ("host-drift", drift),
        ("closes-trend", closes),
    ];
    checks
        .into_iter()
        .filter_map(|(name, check)| check(s).then_some(name))
        .collect()
}

/// The earliest start the input measures among the base rules that fire.
pub(super) fn since(s: &Snapshot, at: u64) -> Option<u64> {
    let hours = [
        age(s).then_some(s.review_age_hours),
        critical(s).then_some(s.critical_idle_hours),
    ];
    hours
        .into_iter()
        .flatten()
        .map(|hours| at.saturating_sub((hours * 3600.0).round() as u64))
        .min()
}

/// Unix seconds now.
pub(super) fn clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// `stalled_at=<time> noticed_at=<time>` in UTC.
pub(super) fn times(stalled: u64, noticed: u64) -> String {
    let text = |seconds: u64| {
        i64::try_from(seconds)
            .ok()
            .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
            .map_or_else(
                || "unknown".to_owned(),
                |time| time.to_rfc3339_opts(SecondsFormat::Secs, true),
            )
    };
    format!("stalled_at={} noticed_at={}", text(stalled), text(noticed))
}
