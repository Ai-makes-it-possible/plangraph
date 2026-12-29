use super::Capabilities;
use crate::fleet_series::Rss;
use serde::{Deserialize, Serialize};

pub(crate) const MAX_AGE_S: u64 = crate::host_readiness::MAX_AGE_SECS;

/// Refuse old or future evidence while keeping the kind of evidence in the diagnostic.
pub(crate) fn age(now: u64, ts: u64, name: &str, limit: u64) -> Result<(), String> {
    let elapsed = now
        .checked_sub(ts)
        .ok_or_else(|| format!("unknown: future {name}"))?;
    if elapsed > limit {
        return Err(format!("unknown: {name} {elapsed} s old"));
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct HostReading {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) live: Option<super::live::LiveResources>,
    pub host: String,
    #[serde(default)]
    pub host_class: crate::hosts::HostClass,
    pub ts: u64,
    pub reachable: bool,
    pub placement_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_writers: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer_occupancy_refusal: Option<String>,
    #[serde(default)]
    pub controller: bool,
    #[serde(default)]
    pub placement_fallback: bool,
    pub mem_total_mb: Option<u64>,
    pub mem_available_mb: Option<u64>,
    pub mem_floor_mb: u64,
    pub cpus: Option<usize>,
    pub load1: Option<f64>,
    pub load5: Option<f64>,
    pub swap_used_mb: Option<u64>,
    #[serde(default)]
    pub swap_total_mb: Option<u64>,
    pub swap_in_pages_per_s: Option<f64>,
    pub psi_mem_avg10: Option<f64>,
    pub psi_cpu_avg10: Option<f64>,
    pub work_free_bytes: Option<u64>,
    pub cargo_free_bytes: Option<u64>,
    pub cargo_slots_free: Option<usize>,
    #[serde(default)]
    pub top_rss: Option<Vec<Rss>>,
    pub capabilities: Option<Capabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readiness_refusal: Option<String>,
}

pub(crate) fn nonnegative(value: Option<f64>, name: &str) -> Result<f64, String> {
    value
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or_else(|| format!("unknown: {name}"))
}

impl HostReading {
    /// Close full hosts and preserve closures already supplied by the collector or replay.
    pub(crate) fn apply_writer_capacity(&mut self, capacity: u64) {
        self.placement_open &= self.running_writers.unwrap_or(0) < capacity;
    }

    /// One line of the readings a placement decision rests on, for the decision log.
    pub(crate) fn inputs(&self) -> String {
        let gib = |bytes: Option<u64>| bytes.map_or("?".into(), |b| (b >> 30).to_string());
        let mb = |value: Option<u64>| value.map_or("?".into(), |m| m.to_string());
        let metric = |value: Option<f64>| {
            value
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map_or("?".into(), |v| v.to_string())
        };
        let load = match (self.load1, self.cpus) {
            (Some(load), Some(cpus)) if cpus > 0 => format!("{:.2}", load / cpus as f64),
            _ => "?".into(),
        };
        // The report parser splits the RSS list off at this marker; process names may hold spaces.
        let rss = self.top_rss.as_ref().map_or_else(
            || "null".into(),
            |rss| serde_json::to_string(rss).unwrap_or_else(|_| "null".into()),
        );
        let live = self.live.as_ref().map_or_else(String::new, |live| {
            format!(
                " psi_cpu_avg10={} psi_io_avg10={} psi_cpu_avg60={} writer_profile_load={} writer_profile_pressure={}",
                metric(self.psi_cpu_avg10), metric(live.io), metric(live.cpu_avg60), live.load_limit, live.pressure_limit
            )
        });
        format!(
            "mem_available_mb={} load_per_core={load} work_free_gb={} cargo_free_gb={} \
             mem_total_mb={} swap_total_mb={} swap_used_mb={} swap_in_pages_per_s={} \
             psi_mem_avg10={}{live} top_rss={rss}",
            mb(self.mem_available_mb),
            gib(self.work_free_bytes),
            gib(self.cargo_free_bytes),
            mb(self.mem_total_mb),
            mb(self.swap_total_mb),
            mb(self.swap_used_mb),
            metric(self.swap_in_pages_per_s),
            metric(self.psi_mem_avg10),
        )
    }
}
