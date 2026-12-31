use super::adapters::{quota_snapshots, Env};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub(super) mod booked;
mod center;
pub(super) mod native_merge;
pub(super) mod native_observation;
pub(super) use center::{native_reads_local, rows_for_host, StaleQuota};
/// Read the first non-null alias supplied by the producer.
pub(crate) fn field<'a>(r: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|n| r.get(n).filter(|v| !v.is_null()))
}
/// Read the provider and account from a quota snapshot row.
pub(crate) fn identity(row: &Value) -> Option<(&str, &str)> {
    identity_with(row, false)
}
/// The pool readout's identity: an empty connection id names no account, the provider suffix
/// does. The other readers keep `identity`, which reads an empty id as the account itself.
pub(super) fn pool_identity(row: &Value) -> Option<(&str, &str)> {
    identity_with(row, true)
}
fn identity_with(row: &Value, empty_id_is_absent: bool) -> Option<(&str, &str)> {
    let name = row["provider"].as_str()?;
    let (provider, suffix) = name.split_once(':').unwrap_or((name, ""));
    let account = field(row, &["connection_id", "connectionId"])
        .and_then(Value::as_str)
        .filter(|id| !(empty_id_is_absent && id.is_empty()))
        .unwrap_or(suffix);
    Some((provider, account))
}
/// Decode the observation timestamp field across supported producer formats.
pub(crate) fn observed(row: &Value) -> Option<&Value> {
    field(row, &["created_at", "createdAt", "timestamp"])
}
/// Decode the window kind across supported producer formats.
pub(crate) fn window(row: &Value) -> Option<&str> {
    field(row, &["window_key", "windowKey"]).and_then(Value::as_str)
}
/// Read the producer's exhaustion flag independently of its percentage.
pub(crate) fn exhaustion(row: &Value) -> Option<bool> {
    match field(row, &["is_exhausted", "isExhausted"])? {
        v if v == true || v == 1 || v == "1" || v == "true" => Some(true),
        v if v == false || v == 0 || v == "0" || v == "false" => Some(false),
        _ => None,
    }
}

/// Read the observed percentage without using the policy exhaustion flag.
pub(crate) fn observed_remaining_percent(row: &Value) -> Option<f64> {
    field(
        row,
        &[
            "remaining_percentage",
            "remainingPercentage",
            "remainingPct",
        ],
    )
    .and_then(Value::as_f64)
    .filter(|q| (0.0..=100.0).contains(q))
}

/// Decode effective quota headroom for routing, treating exhaustion as zero.
pub(super) fn remaining_percent(row: &Value) -> Option<f64> {
    if exhaustion(row) == Some(true) {
        return Some(0.0);
    }
    observed_remaining_percent(row)
}
fn stamp(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_f64() {
        return n.is_finite().then_some(if n > 1e11 {
            (n / 1000.0) as i64
        } else {
            n as i64
        });
    }
    let s = v.as_str()?;
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|t| t.timestamp())
        .ok()
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f")
                .ok()
                .map(|t| t.and_utc().timestamp())
        })
}
/// Latest instant the pool readout reports: nanoseconds fit an i64 (year 2255).
pub(super) const STAMP_MAX_NS: i128 = 9_000_000_000 * 1_000_000_000;
/// `stamp_ns` clamps to this, far inside i128, so arithmetic on any stored value cannot overflow
/// while an absurd instant still ranks before or after every real one.
const STAMP_BOUND_NS: i128 = 1_000_000_000_000_000_000_000_000;
/// Epoch nanoseconds for the pool readout: one instant ranks the same in any form, and
/// observations inside one second still order. A number is read as the decimal the store wrote
/// (a float cannot hold 1800000000.1, its shortest decimal can); the snapshot reader hands
/// numeric times over as that decimal text, since a JSON number is rounded when decoded. A
/// zone-less text is UTC, and `T` or a space may separate date and time. Every parseable
/// instant has a rank, clamped to +-`STAMP_BOUND_NS`; whether it is a usable reading (not
/// future, not before 1970, not after `STAMP_MAX_NS`) is the caller's decision, taken after the
/// newest row is chosen.
pub(crate) fn stamp_ns(v: &Value) -> Option<i128> {
    use chrono::{DateTime, NaiveDateTime, Utc};
    let text = v.as_f64().map(|n| n.to_string());
    let s = text.as_deref().or_else(|| v.as_str().map(str::trim))?;
    let ns = if s.bytes().all(|b| b"0123456789+-.eE".contains(&b)) && s.parse::<f64>().is_ok() {
        decimal_ns(s)?
    } else {
        let ns = |t: DateTime<Utc>| {
            i128::from(t.timestamp()) * 1_000_000_000 + i128::from(t.timestamp_subsec_nanos())
        };
        DateTime::parse_from_rfc3339(s)
            .or_else(|_| DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f%#z"))
            .map(|t| ns(t.to_utc()))
            .ok()
            .or_else(|| {
                ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"]
                    .iter()
                    .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
                    .map(|t| ns(t.and_utc()))
            })?
    };
    Some(ns.clamp(-STAMP_BOUND_NS, STAMP_BOUND_NS))
}
/// A decimal number text (checked by the caller to be a finite float) as nanoseconds: seconds,
/// or milliseconds once the value passes 1e11 as in the legacy reader. The digits and the
/// exponent are scaled as text, never routed through a float (which keeps 15 to 17 digits), and
/// the fraction is cut at the nanosecond. The float is read only for the size of the value.
fn decimal_ns(text: &str) -> Option<i128> {
    let n = text.parse::<f64>().ok().filter(|n| n.is_finite())?;
    if n.abs() > 1e15 {
        return Some(if n < 0.0 {
            -STAMP_BOUND_NS
        } else {
            STAMP_BOUND_NS
        });
    }
    let places: i64 = if n > 1e11 { 6 } else { 9 };
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, ""));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    // The digits and how many of them lie before the decimal point, leading zeros dropped.
    let all = format!("{whole}{fraction}");
    let digits = all.trim_start_matches('0');
    if digits.is_empty() {
        return Some(0); // a zero mantissa is zero whatever its exponent says
    }
    // An exponent past i64 is a float underflow when negative (the size check refused the rest).
    let exponent = match exponent.parse::<i64>() {
        _ if exponent.is_empty() => 0,
        Ok(exponent) => exponent,
        Err(_) if exponent.starts_with('-') => return Some(0),
        Err(_) => return None,
    };
    let point = (whole.len() as i64)
        .saturating_add(exponent)
        .saturating_sub((all.len() - digits.len()) as i64);
    // The first `point + places` digits are the value in units of 10^-places of the unit. The
    // size check above bounds `point` near 16, so more than 25 digits cannot be a real value.
    let keep = point.saturating_add(places).max(0);
    if keep > 38 {
        return None;
    }
    let kept: String = digits
        .chars()
        .chain(std::iter::repeat('0'))
        .take(keep as usize)
        .collect();
    let value = if kept.is_empty() {
        0
    } else {
        kept.parse::<i128>().ok()?
    };
    Some(if text.starts_with('-') { -value } else { value })
}
/// Latest snapshot per account/window; stale or malformed windows disable that
/// account, never an independent healthy account. Hourly store default: 3 hours.
pub(super) fn remaining(rows: &Value, now: i64, max_age: i64) -> Option<f64> {
    remaining_for(rows, "codex", now, max_age)
}

pub(crate) fn remaining_for(rows: &Value, target: &str, now: i64, max_age: i64) -> Option<f64> {
    account_quota(rows, target, now, max_age)
        .into_values()
        .filter(|account| !account.incomplete)
        .filter_map(|account| account.fresh)
        .reduce(f64::max)
}

#[derive(Debug, Default)]
pub(super) struct AccountQuota {
    pub fresh: Option<f64>,
    pub incomplete: bool,
    pub stale: bool,
}

/// Keep the lowest fresh window and track incomplete data separately for each account.
pub(super) fn account_quota(
    rows: &Value,
    target: &str,
    now: i64,
    max_age: i64,
) -> BTreeMap<String, AccountQuota> {
    let mut latest: BTreeMap<(&str, &str), (i64, Option<f64>, bool)> = BTreeMap::new();
    let mut accounts = BTreeMap::<String, AccountQuota>::new();
    for r in rows.as_array().into_iter().flatten() {
        let Some((provider, account)) = identity(r) else {
            continue;
        };
        if provider != target {
            continue;
        }
        let Some(window) = window(r) else {
            accounts.entry(account.into()).or_default().incomplete = true;
            continue;
        };
        let Some(at) = observed(r).and_then(stamp).filter(|at| *at <= now) else {
            accounts.entry(account.into()).or_default().incomplete = true;
            continue;
        };
        let stale = now.saturating_sub(at) > max_age;
        let q = (!stale).then(|| remaining_percent(r)).flatten();
        let value = latest.entry((account, window)).or_insert((at, q, stale));
        if at >= value.0 {
            *value = (at, q, stale);
        }
    }
    for ((name, _), (_, remaining, stale)) in latest {
        let account = accounts.entry(name.into()).or_default();
        account.stale |= stale;
        if let Some(remaining) = remaining {
            account.fresh = Some(
                account
                    .fresh
                    .map_or(remaining, |fresh| fresh.min(remaining)),
            );
        } else {
            account.incomplete = true;
        }
    }
    accounts
}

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
/// the weekly window, `weekly_floor`) is above it again: per account the latest reset among its
/// exhausted windows. An account that names no reset or only one already past, or that has no
/// fresh weekly reading when a weekly floor is set, cannot be dated and is left out. `None` when
/// no account can be dated.
pub(crate) fn reset_after(
    rows: &Value,
    provider: &str,
    floor: f64,
    weekly_floor: Option<f64>,
    now: i64,
    max_age: i64,
) -> Option<i64> {
    let mut back: BTreeMap<String, Option<i64>> = BTreeMap::new();
    let mut weekly_seen = std::collections::BTreeSet::new();
    for window in windows(rows, now, max_age) {
        if window.provider == provider && window.window == WEEKLY && window.remaining.is_some() {
            weekly_seen.insert(window.account.clone());
        }
        let limit = match weekly_floor {
            Some(weekly) if window.window == WEEKLY => weekly,
            _ => floor,
        };
        if window.provider != provider || window.remaining.is_none_or(|left| left > limit) {
            continue;
        }
        let entry = back.entry(window.account).or_insert(Some(i64::MIN));
        *entry = (*entry).zip(window.reset).map(|(a, b)| a.max(b));
    }
    back.into_iter()
        .filter(|(account, _)| weekly_floor.is_none() || weekly_seen.contains(account))
        .filter_map(|(_, reset)| reset.filter(|at| *at > now))
        .min()
}

/// Read the live quota snapshots under the collector's deadline.
pub(crate) fn shadow_rows(
    env: &Env,
    repo: &Path,
    end: std::time::Instant,
) -> Result<Value, String> {
    let _deadline = super::deadline::Deadlines {
        work: end,
        launch: end,
        hard: end,
    }
    .install();
    quota_snapshots(env, repo)
}

/// Print the most recent available observation for each provider, account and window;
/// `pool` prints the per-window readout of the codex pool instead.
pub fn run_status(env: &Env, args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("pool") => return super::pool::run_pool(env, &args[1..]),
        Some("native-observe") => return native_observation::run(env, &args[1..]),
        Some("native-merge") => return native_merge::run(env, &args[1..]),
        Some(verb @ ("--export" | "--push")) => {
            return super::quota_publish::run(env, verb, &args[1..])
        }
        _ => {}
    }
    let mut effective = env.clone();
    match args {
        [] => {}
        [flag, path] if flag == "--db" && !path.is_empty() => {
            effective.insert("QUOTA_SNAPSHOT_DB".into(), path.clone());
        }
        _ => {
            eprintln!("usage: plangraph quota [--db PATH | --export PATH | --push SSH_DESTINATION | pool | native-observe | native-merge]");
            return 2;
        }
    }
    let result = std::env::current_dir()
        .ok()
        .and_then(|repo| quota_snapshots(&effective, &repo).ok());
    let mut latest = BTreeMap::new();
    for row in result
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some((provider, account)) = identity(row) else {
            continue;
        };
        let Some(window) = window(row) else { continue };
        let Some(observed) = observed(row) else {
            continue;
        };
        let Some(at) = stamp(observed) else { continue };
        if [provider, account, window]
            .iter()
            .any(|s| s.chars().any(char::is_control))
        {
            continue;
        }
        let entry = latest
            .entry((provider, account, window))
            .or_insert((at, row, observed));
        if at >= entry.0 {
            *entry = (at, row, observed);
        }
    }
    if latest.is_empty() {
        println!("quota unknown");
    } else {
        println!("provider\taccount\twindow\tused / limit\tobserved at");
        for ((provider, account, window), (_, row, observed)) in latest {
            let usage = remaining_percent(row).map_or_else(
                || "unknown".into(),
                |left| {
                    let used = format!("{:.1}", 100.0 - left);
                    format!("{}% / 100%", used.trim_end_matches(".0"))
                },
            );
            println!("{provider}\t{account}\t{window}\t{usage}\t{observed}");
        }
    }
    0
}

#[cfg(test)]
mod tests;
