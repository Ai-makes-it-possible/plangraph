use super::Capabilities;
use crate::fleet_series::Rss;
use serde::{Deserialize, Serialize};
use std::path::Path;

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
    pub host: String,
    #[serde(default)]
    pub host_class: crate::hosts::HostClass,
    pub ts: u64,
    pub reachable: bool,
    #[serde(default)]
    pub probe_error: Option<String>,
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
    #[serde(default)]
    pub ramp_mb: Option<u64>,
    pub cpus: Option<usize>,
    pub load1: Option<f64>,
    pub load5: Option<f64>,
    pub swap_used_mb: Option<u64>,
    #[serde(default)]
    pub swap_total_mb: Option<u64>,
    pub swap_in_pages_per_s: Option<f64>,
    pub psi_mem_avg10: Option<f64>,
    pub psi_cpu_avg10: Option<f64>,
    #[serde(default)]
    pub psi_io_avg10: Option<f64>,
    pub work_free_bytes: Option<u64>,
    /// The destination will measure the unnamed seat's work disk during admission.
    #[serde(skip)]
    pub defer_work_disk: bool,
    /// The standalone seat has already applied local startup checks at the launch boundary.
    #[serde(skip)]
    pub local_seat: bool,
    pub cargo_free_bytes: Option<u64>,
    pub cargo_slots_free: Option<usize>,
    #[serde(default)]
    pub work_drive: Option<String>,
    #[serde(default)]
    pub cargo_drive: Option<String>,
    #[serde(default)]
    pub work_floor_bytes: Option<u64>,
    #[serde(default)]
    pub min_free_gb: Option<u64>,
    #[serde(default)]
    pub max_load_per_core: Option<f64>,
    #[serde(default)]
    pub writers_running: Option<u64>,
    #[serde(default)]
    pub writer_places: Option<u64>,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub top_rss: Option<Vec<Rss>>,
    pub capabilities: Option<Capabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<super::release::ReleaseEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readiness_refusal: Option<String>,
}

pub(crate) fn nonnegative(value: Option<f64>, name: &str) -> Result<f64, String> {
    value
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or_else(|| format!("unknown: {name}"))
}

/// A display name includes the selected volume when the input names one.
pub(super) fn volume_name(drive: Option<&str>) -> String {
    drive.map_or_else(String::new, |path| format!(" ({path})"))
}

/// Measure the remaining bytes above the selected volume's floor.
pub(super) fn disk_headroom(
    free: Option<u64>,
    floor: u64,
    kind: &str,
    drive: Option<&str>,
) -> Result<u64, String> {
    let free = free.ok_or_else(|| format!("unknown: {kind} disk free bytes"))?;
    free.checked_sub(floor).ok_or_else(|| {
        format!(
            "{kind} disk{} {free} bytes < floor {floor} bytes",
            volume_name(drive)
        )
    })
}

impl HostReading {
    /// Keep the existing local overflow ceiling for measured swap on every candidate.
    pub(super) fn require_swap_headroom(&self) -> Result<(), String> {
        match self.swap_used_mb.zip(self.swap_total_mb) {
            Some((used, total)) if used <= total => {
                if u128::from(used) * 10 > u128::from(total) * 9 {
                    return Err(format!("swap nearly full: {used} of {total} MiB used"));
                }
            }
            _ if self.live => return Err("unknown: swap used or total memory".into()),
            _ => {}
        }
        Ok(())
    }

    /// Tell coverage checks whether this candidate supplied the facts its workload needs.
    pub(super) fn measured(&self, request: &super::Request) -> bool {
        self.reachable
            && self.probe_error.is_none()
            && super::reading_age(request.now, self.ts).is_ok()
            && self
                .mem_total_mb
                .zip(self.mem_available_mb)
                .is_some_and(|(total, available)| total > 0 && available <= total)
            && crate::host_probe::CpuHeadroom::new(
                self.load1,
                self.cpus.unwrap_or_default() as u64,
                self.psi_cpu_avg10,
            )
            .is_some()
            && nonnegative(self.psi_mem_avg10, "memory pressure").is_ok()
            && nonnegative(self.swap_in_pages_per_s, "swap-in rate").is_ok()
            && self.work_free_bytes.is_some()
            && (!request.class.needs_cargo() || self.cargo_free_bytes.is_some())
            && (self.local_seat
                || self.readiness_refusal.is_none()
                    && self
                        .release
                        .as_ref()
                        .is_some_and(|release| release.behind_main.is_some())
                    && self.capabilities.as_ref().is_some_and(|ready| {
                        ready.require(request.class, request.now, self.live).is_ok()
                    }))
    }

    /// Compare the installed release with the caller's contract and return its measured lag.
    pub(super) fn require_release(
        &self,
        wanted: super::release::ReleaseContract,
        now: u64,
    ) -> Result<u64, String> {
        let Some(release) = &self.release else {
            if !self.live
                && self.behind_main().unwrap_or(0) == 0
                && wanted == super::release::ReleaseContract::default()
            {
                return Ok(0);
            }
            return Err(
                "unknown: installed release attestation (launch protocol and record schemas)"
                    .into(),
            );
        };
        let installed_lag = release.require(wanted, now)?;
        let behind = self.behind_main().unwrap_or(installed_lag);
        if behind > super::release::MAX_COMMITS_BEHIND_MAIN {
            return Err(format!(
                "behind main by {behind} commits exceeds the placement limit"
            ));
        }
        Ok(installed_lag)
    }

    /// Apply the coordinator's current hold to this placement candidate.
    pub(super) fn apply_worker_hold(&mut self, state: &Path) {
        if let Some(reason) = crate::worker_host::placement_refusal(state, &self.host) {
            self.placement_open = false;
            self.probe_error = Some(reason.into());
        }
    }

    /// Close full hosts and preserve closures already supplied by the collector or replay.
    pub(crate) fn apply_writer_capacity(&mut self, capacity: u64) {
        self.placement_open &=
            self.running_writers.or(self.writers_running).unwrap_or(0) < capacity;
    }

    /// Keep both checkout lag and installed release lag visible to the chooser.
    pub fn behind_main(&self) -> Option<u64> {
        self.release
            .as_ref()
            .and_then(|release| release.behind_main)
            .into_iter()
            .chain(
                self.capabilities
                    .as_ref()
                    .and_then(|caps| caps.checkout_behind_main),
            )
            .max()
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
        format!(
            "mem_available_mb={} load_per_core={load} work_free_gb={} cargo_free_gb={} \
             mem_total_mb={} swap_total_mb={} swap_used_mb={} swap_in_pages_per_s={} \
             psi_mem_avg10={} psi_cpu_avg10={} psi_io_avg10={} writers_running={} writer_places={} behind_main={} received_at={} top_rss={rss}",
            mb(self.mem_available_mb),
            gib(self.work_free_bytes),
            gib(self.cargo_free_bytes),
            mb(self.mem_total_mb),
            mb(self.swap_total_mb),
            mb(self.swap_used_mb),
            metric(self.swap_in_pages_per_s),
            metric(self.psi_mem_avg10),
            metric(self.psi_cpu_avg10),
            metric(self.psi_io_avg10),
            mb(self.writers_running.or(self.running_writers)),
            mb(self.writer_places),
            mb(self.behind_main()),
            self.ts,
        )
    }
}
