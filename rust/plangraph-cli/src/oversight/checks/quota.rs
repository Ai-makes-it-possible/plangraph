use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Sample {
    pub at: i64,
    pub used: f64,
    pub reset: i64,
    pub cohort: Vec<String>,
}

/// Checkpoint quota pool readings and evaluate remaining runway.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let bin = ctx.home.join(".local/bin/plangraph");
    let bin = bin.to_str().ok_or("plangraph path is not UTF-8")?;
    let output = ctx.probe.run(bin, &["quota", "pool"])?;
    if output.code != Some(0) {
        return Err("quota pool snapshot reader failed".into());
    }
    let report: Value =
        serde_json::from_str(&output.stdout).map_err(|_| "invalid quota pool snapshot")?;
    let pool = report["pool"]
        .as_str()
        .ok_or("quota snapshot lacks a pool")?;
    let windows = report["windows"]
        .as_array()
        .ok_or("quota snapshot lacks windows")?;
    if report["status"] != "ok" || windows.is_empty() {
        return Err("quota snapshot has no usable windows".into());
    }
    let mut history: BTreeMap<String, Vec<Sample>> = if ctx.prior.is_null() {
        BTreeMap::new()
    } else {
        serde_json::from_value(ctx.prior.clone()).map_err(|_| "invalid quota history")?
    };
    let oldest = ctx.now.saturating_sub(ctx.check.limit);
    let mut current = BTreeMap::new();
    let mut signals = Vec::new();
    let mut unreadable = 0;
    for row in windows {
        let Some((window, sample)) = parse(row) else {
            unreadable += 1;
            continue;
        };
        let mut samples = history.remove(window).unwrap_or_default();
        samples.retain(|other| {
            other.at >= oldest
                && other.at < sample.at
                && other.reset == sample.reset
                && other.cohort == sample.cohort
        });
        samples.push(sample);
        if let Some(signal) = project(pool, window, &samples, ctx.now) {
            signals.push(signal);
        }
        current.insert(window.to_owned(), samples);
    }
    if current.is_empty() {
        return Err("quota snapshot contains no measurable windows".into());
    }
    if unreadable > 0 {
        history.retain(|_, samples| {
            samples.retain(|sample| sample.at >= oldest);
            !samples.is_empty()
        });
        current.append(&mut history);
    }
    signals.sort_by_key(|signal| std::cmp::Reverse(signal.severity));
    signals.truncate(1);
    Ok(Observation {
        blind: (unreadable > 0).then(|| format!("{unreadable} quota windows are unreadable")),
        signals,
        data: json!(current),
        complete: unreadable == 0,
    })
}

fn parse(row: &Value) -> Option<(&str, Sample)> {
    let mut cohort: Vec<_> = row["accounts"]
        .as_array()?
        .iter()
        .filter_map(|account| account["account"].as_str().map(str::to_owned))
        .collect();
    cohort.sort();
    let sample = Sample {
        at: row["observed_at_ns"].as_i64()? / 1_000_000_000,
        used: row["used_pct"].as_f64()?,
        reset: row["reset_at"].as_f64()? as i64,
        cohort,
    };
    (sample.used.is_finite() && !sample.cohort.is_empty())
        .then_some((row["window"].as_str()?, sample))
}

pub(super) fn project(pool: &str, window: &str, samples: &[Sample], now: i64) -> Option<Signal> {
    let first = samples.first()?;
    let last = samples.last()?;
    let delta = last.at.saturating_sub(first.at);
    let burn = (last.used - first.used) * 3600.0 / delta as f64;
    let reset = last.reset.saturating_sub(now) as f64 / 3600.0;
    if delta <= 0 || !burn.is_finite() || burn <= 0.0 || reset <= 0.0 {
        return None;
    }
    let runway = (100.0 - last.used).max(0.0) / burn;
    if runway >= reset {
        return None;
    }
    let severity = if runway < reset / 2.0 {
        Severity::Urgent
    } else {
        Severity::Warn
    };
    let mut signal = Signal::new(
        pool,
        severity,
        &format!("{pool} {window} quota has {runway:.1} h of runway and resets in {reset:.1} h"),
    );
    signal.key = Some(format!("quota.runway:{pool}"));
    signal.evidence = json!({"pool": pool,"window": window,"runway_hours":runway,"hours_to_reset":reset,"burn_percent_per_hour":burn});
    Some(signal)
}
