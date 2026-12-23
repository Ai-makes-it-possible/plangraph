//! `host.load`: for every work host the task creation rate, the processors each program group
//! keeps busy and the units that restart. A measure that could not be read is reported as
//! unavailable. A warning needs the same pattern in two passes running.

use super::{Context, Observation};
use crate::{
    fast_checks::fleet::load,
    oversight::finding::{Severity, Signal},
    site::config::{expand, SiteConfig},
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

pub(super) const ID: &str = "host.load";
const CREATIONS_PER_S: f64 = 20.0;
const RESTARTS_PER_PASS: u64 = 2;

/// What one pass keeps of a host for the next.
#[derive(Default, Deserialize, Serialize)]
struct Kept {
    counters: Option<Counters>,
    /// Keys whose pattern showed in the last reading.
    hot: BTreeSet<String>,
    /// Keys reported in the last pass that could measure them.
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

/// The measure a finding key rests on.
fn measure(key: &str) -> &'static str {
    if key.ends_with(":churn") {
        "creations"
    } else {
        "restarts"
    }
}

/// The view and warnings from the earlier state and this pass's readings.
fn observe(prior: &Value, readings: Vec<(String, Option<Counters>)>) -> Observation {
    let mut earlier: BTreeMap<String, Kept> =
        serde_json::from_value(prior["state"].clone()).unwrap_or_default();
    let (mut view, mut state) = (serde_json::Map::new(), BTreeMap::new());
    let (mut signals, mut silent, mut complete) = (Vec::new(), Vec::new(), true);
    for (host, reading) in readings {
        let mut kept = earlier.remove(&host).unwrap_or_default();
        let Some(now) = reading else {
            view.insert(host.clone(), json!({"unavailable": {"host": "no reading"}}));
            complete = false;
            silent.push(host.clone());
            state.insert(host, kept);
            continue;
        };
        let rates = rates(kept.counters.as_ref(), &now);
        let found = patterns(&host, &rates);
        for (key, summary) in found.iter().filter(|(key, _)| kept.hot.contains(*key)) {
            let mut signal = Signal::new(&host, Severity::Warn, summary);
            signal.key = Some(key.clone());
            signal.evidence = json!({"host": host, "rates": rates});
            signals.push(signal);
        }
        // An open warning whose measure is missing now is neither confirmed nor cleared.
        let unmeasured: BTreeSet<String> = kept
            .warned
            .iter()
            .filter(|key| rates.unavailable.contains_key(measure(key)))
            .cloned()
            .collect();
        complete &= unmeasured.is_empty();
        kept.warned = found
            .keys()
            .filter(|key| kept.hot.contains(*key))
            .cloned()
            .chain(unmeasured)
            .collect();
        kept.hot = found.into_keys().collect();
        kept.counters = Some(now);
        let mut row = json!(rates);
        row["restarting_units"] = json!(rates.restarts.as_ref().map(BTreeMap::len));
        view.insert(host.clone(), row);
        state.insert(host, kept);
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
    let site = SiteConfig::load(ctx.home)?;
    let registry = HostRegistry::load(&expand(ctx.home, &site.paths.hosts))
        .map_err(|error| format!("host registry: {error}"))?;
    Ok(observe(&ctx.prior, load::registry_load(&registry)?))
}
