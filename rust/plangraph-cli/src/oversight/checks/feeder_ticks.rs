//! Find a feeder whose recorded ticks, dry ones included, have all ended in an error.
use crate::feeder::shadow::Shadow;
use crate::oversight::finding::{one_line, Severity, Signal};
use serde_json::json;

pub(super) const SUBJECT: &str = "every-tick-failed";
const FAILING_SECONDS: i64 = 900;
/// Older than this the feeder no longer ticks, which `feeder.silent` reports.
const RECENT_SECONDS: i64 = 600;

/// Whether a live error finding, open at `limit` consecutive errors, covers the last 15 minutes:
/// its newest event is that recent. Refusals of settings that leave only shadow rows never end
/// the live streak, so an old streak covers nothing.
pub(super) fn live_covers(streak: i64, limit: i64, last_event: Option<i64>, now: i64) -> bool {
    streak > 0
        && streak >= limit
        && last_event.is_some_and(|at| now.saturating_sub(at) <= FAILING_SECONDS)
}

/// Whether the newest recorded tick ended without an error.
pub(super) fn recovered(samples: &[Shadow]) -> bool {
    samples.last().is_some_and(|row| !row.error)
}

/// One signal once every recorded tick has failed for 15 minutes.
pub(super) fn every_tick_failed(samples: &[Shadow], now: i64) -> Option<Signal> {
    let newest = samples.last().filter(|row| row.error)?;
    let failed = samples.iter().rev().take_while(|row| row.error);
    let (ticks, since) = failed.fold((0, newest.at), |(n, _), row| (n + 1, row.at));
    let seconds = newest.at.saturating_sub(since);
    if seconds < FAILING_SECONDS || now.saturating_sub(newest.at) > RECENT_SECONDS {
        return None;
    }
    let reason = one_line(&pg_worker_core::redact::redact(&newest.reason), 130);
    let summary = format!(
        "every feeder tick failed for {} minutes: {reason}",
        seconds / 60
    );
    let mut signal = Signal::new(SUBJECT, Severity::Urgent, &summary);
    signal.evidence = json!({"path":"feeder/shadow.json", "since":since, "ticks":ticks});
    Some(signal)
}
