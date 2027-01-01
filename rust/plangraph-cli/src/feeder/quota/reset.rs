//! Dating the end of an exhausted quota: the newest snapshot per window and the earliest reset.
use super::{account_quota, field, identity, observed, remaining_percent, stamp, window};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Latest snapshot of one provider, account and window, with the reset the snapshot names.
pub(crate) struct Window {
    pub provider: String,
    pub account: String,
    pub window: String,
    /// Unix seconds of `next_reset_at`, unknown when the snapshot names none.
    pub reset: Option<i64>,
    /// Remaining percent; `None` when the snapshot is stale at `now` or carries no percentage.
    pub remaining: Option<f64>,
}

/// One row per provider, account and window: the newest snapshot observed no later than `now`.
pub(crate) fn windows(rows: &Value, now: i64, max_age: i64) -> Vec<Window> {
    let mut latest: BTreeMap<(String, String, String), (i64, &Value)> = BTreeMap::new();
    for row in rows.as_array().into_iter().flatten() {
        let (Some((provider, account)), Some(window)) = (identity(row), window(row)) else {
            continue;
        };
        let Some(at) = observed(row).and_then(stamp).filter(|at| *at <= now) else {
            continue;
        };
        let key = (provider.to_owned(), account.to_owned(), window.to_owned());
        let entry = latest.entry(key).or_insert((at, row));
        if at >= entry.0 {
            *entry = (at, row);
        }
    }
    latest
        .into_iter()
        .map(|((provider, account, window), (at, row))| Window {
            provider,
            account,
            window,
            reset: field(row, &["next_reset_at", "nextResetAt", "resetAt"]).and_then(stamp),
            remaining: remaining_percent(row).filter(|_| now.saturating_sub(at) <= max_age),
        })
        .collect()
}

/// The window the weekly floor applies to.
pub(crate) const WEEKLY: &str = "weekly";

/// The snapshot rows of the weekly window alone.
pub(crate) fn weekly_rows(rows: &Value) -> Value {
    Value::Array(
        rows.as_array()
            .into_iter()
            .flatten()
            .filter(|row| window(row) == Some(WEEKLY))
            .cloned()
            .collect(),
    )
}

/// The earliest second at which an account of `provider` that is at or below `floor` (or, in
/// the weekly window, the larger of `weekly_floor` and `floor`) is above it again: per account
/// the latest reset among its exhausted windows. Only an account whose windows are all fresh is
/// dated; one that names no reset or only one already past, or that has no fresh weekly reading
/// when a weekly floor is set, is left out. `None` when no account can be dated.
pub(crate) fn reset_after(
    rows: &Value,
    provider: &str,
    floor: f64,
    weekly_floor: Option<f64>,
    now: i64,
    max_age: i64,
) -> Option<i64> {
    let usable = |rows: &Value| -> BTreeSet<String> {
        account_quota(rows, provider, now, max_age)
            .into_iter()
            .filter(|(_, account)| account.usable().is_some())
            .map(|(name, _)| name)
            .collect()
    };
    let complete = usable(rows);
    let weekly_complete = weekly_floor.map(|_| usable(&weekly_rows(rows)));
    let mut back: BTreeMap<String, Option<i64>> = BTreeMap::new();
    for window in windows(rows, now, max_age) {
        if window.provider != provider || !complete.contains(&window.account) {
            continue;
        }
        if weekly_complete
            .as_ref()
            .is_some_and(|week| !week.contains(&window.account))
        {
            continue;
        }
        let limit = match weekly_floor {
            Some(weekly) if window.window == WEEKLY => weekly.max(floor),
            _ => floor,
        };
        if window.remaining.is_none_or(|left| left > limit) {
            continue;
        }
        let entry = back.entry(window.account).or_insert(Some(i64::MIN));
        *entry = (*entry).zip(window.reset).map(|(a, b)| a.max(b));
    }
    back.into_values()
        .filter_map(|reset| reset.filter(|at| *at > now))
        .min()
}
