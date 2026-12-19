//! Report fleet memory skew using live capacity and recent host process samples.
use super::{Context, Observation};
use crate::{
    fast_checks::fleet,
    oversight::finding::{Severity, Signal},
    site::config::{expand, SiteConfig},
};
use pg_worker_core::{
    fleet_series::{self, Rss},
    hosts::HostRegistry,
    run::spawnd_rss::{Sample, SAMPLE_FILE},
};
use serde::Serialize;
use serde_json::json;

pub(super) const ID: &str = "host.memory";
const MAX_PROCESS_SAMPLE_AGE_S: u64 = 180;

#[derive(Clone, Serialize)]
struct Reading {
    host: String,
    mem_total_mb: u64,
    mem_available_mb: u64,
    swap_total_mb: u64,
    swap_free_mb: u64,
    top_rss: Vec<Rss>,
}

impl Reading {
    /// Measure available RAM as a fraction of the reported total.
    fn available(&self) -> f64 {
        self.mem_available_mb as f64 / self.mem_total_mb as f64
    }
}

/// Report each constrained host when a peer has spare memory.
fn signals(rows: &[Reading]) -> Vec<Signal> {
    let Some(spare) = rows
        .iter()
        .filter(|row| row.available() > 0.75)
        .max_by(|a, b| a.available().total_cmp(&b.available()))
    else {
        return Vec::new();
    };
    rows.iter().filter(|row| row.available() < 0.25).map(|row| {
        let names: Vec<_> = row.top_rss.iter().map(|process| process.name.as_str()).collect();
        let processes = if names.is_empty() { "process sample unavailable".to_owned() } else { names.join(", ") };
        let mut signal = Signal::new(
            &row.host,
            Severity::Warn,
            &format!("{} has {:.0}% RAM free, {} has {:.0}% free. Largest processes on {}: {processes}",
                row.host, row.available() * 100.0, spare.host, spare.available() * 100.0, row.host),
        );
        signal.evidence = json!({"constrained": row, "spare": spare});
        signal
    }).collect()
}

/// Observe memory and swap for reachable hosts and keep incomplete comparisons visible.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let site = SiteConfig::load(ctx.home)?;
    let registry = HostRegistry::load(&expand(ctx.home, &site.paths.hosts))
        .map_err(|error| format!("host registry: {error}"))?;
    let series = ctx
        .env
        .get("PLANGRAPH_FLEET_SERIES_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| crate::paths::state(ctx.home).join("fleet"));
    let now = ctx.now.max(0) as u64;
    let mut missing = Vec::new();
    let mut rows = Vec::new();
    for (host, probe) in fleet::registry_capacity(&registry)? {
        let Some(probe) = probe
            .filter(|probe| probe.mem_total_mb > 0 && probe.mem_available_mb <= probe.mem_total_mb)
        else {
            missing.push(host);
            continue;
        };
        let top_rss = fleet_series::read(&series.join(format!("{host}.ndjson")))
            .ok()
            .and_then(|mut history| {
                history.pop().filter(|sample| {
                    sample.reachable
                        && sample.host == host
                        && sample.ts <= now
                        && now - sample.ts <= MAX_PROCESS_SAMPLE_AGE_S
                })
            })
            .map_or_else(Vec::new, |sample| {
                sample.top_rss.into_iter().take(5).collect()
            });
        rows.push(Reading {
            host,
            mem_total_mb: probe.mem_total_mb,
            mem_available_mb: probe.mem_available_mb,
            swap_total_mb: probe.swap_total_mb,
            swap_free_mb: probe.swap_free_mb,
            top_rss,
        });
    }
    let spawner_state = super::operational::sources::spawn_state(ctx, None);
    let spawnd_rss = rss_sample(&spawner_state, std::path::Path::new("/proc"), now);
    let mut alerts = signals(&rows);
    if let Some(sample) = spawnd_rss.as_ref().filter(|sample| sample.over_cap()) {
        let mut signal = Signal::new(
            &format!("{}/pg-spawnd", ctx.host),
            Severity::Warn,
            "pg-spawnd RSS is above its cap",
        );
        signal.evidence = json!({"spawnd_rss": sample});
        alerts.push(signal);
    }
    Ok(Observation {
        signals: alerts,
        data: json!({"hosts": rows, "unavailable": missing, "spawnd_rss": spawnd_rss}),
        complete: missing.is_empty(),
        blind: (!missing.is_empty())
            .then(|| format!("capacity unavailable for {}", missing.join(", "))),
    })
}

/// Read only a recent sample bound to the currently visible local instance.
fn rss_sample(state: &std::path::Path, proc_root: &std::path::Path, now: u64) -> Option<Sample> {
    use std::io::Read;
    let file = std::fs::File::open(state.join(SAMPLE_FILE)).ok()?;
    let sample: Sample = serde_json::from_reader(file.take(4096)).ok()?;
    sample.current(proc_root, now).then_some(sample)
}

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;
