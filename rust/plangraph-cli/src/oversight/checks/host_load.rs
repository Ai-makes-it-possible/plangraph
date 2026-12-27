//! `host.load`: for every work host the task creation rate, the processors each program group
//! keeps busy and the units that restart. A measure that could not be read is reported as
//! unavailable. A warning needs the same pattern in two passes running.

use super::{Context, Observation};
use crate::{
    fast_checks::fleet::load,
    oversight::finding::{Severity, Signal},
    site::config::{expand, path, SiteConfig},
};
use pg_worker_core::{
    host_load::{rates, Counters, Rates},
    hosts::HostRegistry,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
#[path = "host_load_tests.rs"]
mod tests;

pub(in crate::oversight) const ID: &str = "host.load";
const CREATIONS_PER_S: f64 = 20.0;
const RESTARTS_PER_PASS: u64 = 3;
/// A reading this long after the last one did not watch a window: no pattern runs across it.
const GAP_S: f64 = 600.0;

/// What one pass keeps of a host for the next.
#[derive(Default, Deserialize, Serialize)]
struct Kept {
    counters: Option<Counters>,
    /// Keys whose pattern showed in the last reading.
    hot: BTreeSet<String>,
    /// Keys reported and not yet cleared by a complete pass.
    warned: BTreeSet<String>,
}

/// The patterns one interval shows, as finding key and summary.
fn patterns(host: &str, rates: &Rates) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    if let Some(rate) = rates.creations_per_s.filter(|r| *r >= CREATIONS_PER_S) {
        let busiest = rates.cpu_cores.iter().flatten();
        let busiest = busiest
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or_else(String::new, |(group, cores)| {
                format!("; {group} keeps the most processors busy ({cores:.1})")
            });
        found.insert(
            format!("{ID}:{host}:churn"),
            format!("{host}: {rate:.0} tasks started per second in two readings running{busiest}"),
        );
    }
    for (unit, count) in rates.restarts.iter().flatten() {
        if *count >= RESTARTS_PER_PASS {
            found.insert(
                format!("{ID}:{host}:restarts:{unit}"),
                format!(
                    "{host}: unit {unit} keeps restarting, {count} times since the last reading"
                ),
            );
        }
    }
    found
}

/// Whether this pass measured what an open finding rests on.
fn measured(key: &str, before: Option<&Counters>, now: &Counters, rates: &Rates) -> bool {
    if rates.seconds.is_none() {
        return false;
    }
    let Some((_, unit)) = key.split_once(":restarts:") else {
        return !rates.unavailable.contains_key("creations");
    };
    let Some((then, at)) = before
        .and_then(|c| c.restarts.as_ref())
        .zip(now.restarts.as_ref())
    else {
        return false;
    };
    match (then.get(unit), at.get(unit)) {
        (Some(then), Some(at)) => at >= then,
        // Gone from both readings with every manager answering: no longer configured.
        (None, None) => !rates.unavailable.contains_key("restarts"),
        _ => false,
    }
}

/// The view and warnings from the earlier state and this pass's readings.
fn observe(prior: &Value, readings: Vec<(String, Option<Counters>)>) -> Observation {
    let mut earlier: BTreeMap<String, Kept> =
        serde_json::from_value(prior["state"].clone()).unwrap_or_default();
    let (mut view, mut state) = (serde_json::Map::new(), BTreeMap::<String, Kept>::new());
    let (mut signals, mut silent, mut complete) = (Vec::new(), Vec::new(), true);
    let mut quiet = Vec::new();
    for (host, reading) in readings {
        let mut kept = earlier.remove(&host).unwrap_or_default();
        let Some(now) = reading else {
            view.insert(host.clone(), json!({"unavailable": {"host": "no reading"}}));
            complete = false;
            silent.push(host.clone());
            // A missed window: the next reading is a new baseline.
            kept.counters = None;
            kept.hot.clear();
            state.insert(host, kept);
            continue;
        };
        let before = kept.counters.take();
        let rates = rates(before.as_ref(), &now);
        if rates.seconds.is_some_and(|seconds| seconds > GAP_S) {
            kept.hot.clear();
        }
        let found = patterns(&host, &rates);
        // A warning needs two readings running; an open one holds while its pattern shows.
        for (key, summary) in &found {
            if !kept.hot.contains(key) && !kept.warned.contains(key) {
                continue;
            }
            let mut signal = Signal::new(&host, Severity::Warn, summary);
            signal.key = Some(key.clone());
            signal.evidence = json!({"host": host, "rates": rates});
            signals.push(signal);
            kept.warned.insert(key.clone());
        }
        // An open warning whose measure is missing now is neither confirmed nor cleared.
        for key in kept.warned.iter().filter(|key| !found.contains_key(*key)) {
            if measured(key, before.as_ref(), &now, &rates) {
                quiet.push((host.clone(), key.clone()));
            } else {
                complete = false;
            }
        }
        kept.hot = found.into_keys().collect();
        kept.counters = Some(now);
        let mut row = json!(rates);
        row["restarting_units"] = json!(rates.restarts.as_ref().map(BTreeMap::len));
        view.insert(host.clone(), row);
        state.insert(host, kept);
    }
    // The inbox clears only on a complete pass, so a quiet warning is remembered until one.
    if complete {
        for (host, key) in quiet {
            if let Some(kept) = state.get_mut(&host) {
                kept.warned.remove(&key);
            }
        }
    }
    Observation {
        signals,
        data: json!({"hosts": view, "state": state}),
        complete,
        blind: (!silent.is_empty())
            .then(|| format!("load counters unavailable for {}", silent.join(", "))),
    }
}

/// Read every work host of the registry and compare with the last pass.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let (site, text) = SiteConfig::load_with_text(&path(ctx.home))?;
    let registry = HostRegistry::load(&expand(ctx.home, &site.paths.hosts))
        .map_err(|error| format!("host registry: {error}"))?;
    let mut observation = observe(&ctx.prior, load::registry_load(&registry)?);
    if let Some((text, words)) = text.as_deref().zip(crate::settings_page::words(ctx.env)) {
        let report = pg_worker_core::settings_report::capture(
            "examples/site.toml.example",
            text,
            None,
            &registry.self_host().id,
            ctx.now,
            ctx.check.period,
            &words,
        );
        if let Some(report) = report {
            observation.data["settings_loads"] = json!([report]);
        }
    }
    Ok(observation)
}
