//! Feeder policy, host readings and the host-level admission floors.
use super::*;
use pg_worker_core::usage_evidence;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub max_writers: BTreeMap<String, usize>,
    pub host_aliases: BTreeMap<String, String>,
    pub quota_max_age_seconds: i64,
    pub quota_facts_max_age_seconds: i64,
    pub ram_per_run_bytes: u64,
    pub ram_floor_bytes: u64,
    pub windows_ram_floor_bytes: u64,
    pub disk_floor_bytes: u64,
    pub quota_floor_percent: f64,
    pub writer_models: Vec<WriterBudget>,
    pub cpu_pressure_max_percent: f64,
    pub facts_max_age_seconds: i64,
    pub estimate_tokens: u64,
    /// How long a tick may start new batches after service entry.
    pub tick_budget_seconds: u64,
    /// Related ready items one writer batch may hold; 1 keeps one item per run.
    pub batch_max_items: usize,
    pub barren_window_runs: usize,
    pub barren_pause_runs: usize,
    pub barren_family_pause_runs: usize,
    pub landing_backlog_max: Option<usize>,
    /// Above this many open pull requests only the missing parts of started items are taken.
    pub open_pr_bound: Option<usize>,
    /// No start once the tokens of the last hour reach this number; unset is no bound.
    pub token_budget_per_hour: Option<u64>,
    /// The one computer that may start writers; unset or empty, none does.
    pub live_host: Option<String>,
    /// Set by a dry tick of a computer that may start: starts of the last hour and their limit.
    #[serde(skip)]
    pub dry_starts: Option<(usize, usize)>,
    /// Set by a tick of a computer that may start: it starts one batch and no more.
    #[serde(skip)]
    pub one_start: bool,
    /// Give the launcher an explicit roster even for a one-item pick.
    #[serde(skip)]
    pub pick_input: bool,
    /// Only eligible native inputs may consume the trial timer's proposal slots.
    #[serde(skip)]
    pub trial_pick: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            max_writers: BTreeMap::from([
                ("coding-vm".into(), 3),
                ("dell-build".into(), 5),
                ("ws-build".into(), 8),
                ("tower-1".into(), 2),
            ]),
            host_aliases: BTreeMap::new(),
            quota_max_age_seconds: 10_800,
            quota_facts_max_age_seconds: 900,
            ram_per_run_bytes: 4_000_000_000,
            ram_floor_bytes: 3_000_000_000,
            windows_ram_floor_bytes: 6_000_000_000,
            disk_floor_bytes: 10_000_000_000,
            quota_floor_percent: 10.0,
            writer_models: Vec::new(),
            cpu_pressure_max_percent: 50.0,
            facts_max_age_seconds: 300,
            estimate_tokens: 100_000,
            tick_budget_seconds: TICK_WORK_SECS,
            batch_max_items: 6,
            barren_window_runs: 6,
            barren_pause_runs: 4,
            barren_family_pause_runs: 3,
            landing_backlog_max: None,
            open_pr_bound: None,
            token_budget_per_hour: None,
            live_host: None,
            dry_starts: None,
            one_start: false,
            pick_input: false,
            trial_pick: false,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostFacts {
    pub host: String,
    pub free_ram_bytes: u64,
    pub free_disk_bytes: u64,
    pub quota_remaining_percent: Option<f64>,
    #[serde(default)]
    pub cpu_pressure_avg300: Option<f64>,
    /// Unix seconds; admission compares with the caller's clock, not an internal clock.
    pub observed_at: i64,
    #[serde(default)]
    pub running_writers: usize,
    #[serde(default)]
    pub kill_switch: bool,
    #[serde(default)]
    pub now: i64,
    #[serde(skip)]
    pub fleet: Fleet,
}
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "admission", content = "reason", rename_all = "snake_case")]
pub enum Admission {
    Admit,
    Refuse(String),
}

pub fn admit(f: &HostFacts, p: &Policy) -> Admission {
    refusals(f, p, None)
        .into_iter()
        .next()
        .map_or(Admission::Admit, Admission::Refuse)
}

/// Admission failures in check order. An unavailable quota reading has no floor to enforce.
pub fn refusals(f: &HostFacts, p: &Policy, quota_stale: Option<&str>) -> Vec<String> {
    let mut reasons = Vec::new();
    let limit = writer_limit(&f.host, p);
    if f.kill_switch {
        reasons.push("kill_switch".into());
    }
    if !p.valid_limits() {
        reasons.push("invalid_policy".into());
    }
    if f.observed_at > f.now || f.now.saturating_sub(f.observed_at) > p.facts_max_age_seconds {
        reasons.push("stale_facts".into());
    }
    if limit.is_none() {
        reasons.push(format!("unknown_host:{}", f.host));
    }
    if let Some(pressure) = f
        .cpu_pressure_avg300
        .filter(|n| *n > p.cpu_pressure_max_percent)
    {
        reasons.push(format!(
            "cpu_pressure avg300={pressure} > {}",
            p.cpu_pressure_max_percent
        ));
    }
    if f.fleet.known {
        if f.fleet.error.is_some() {
            reasons.push("attempts_unavailable".into());
        } else {
            let barren = f
                .fleet
                .host_recent
                .iter()
                .filter(|class| *class != "ok")
                .count();
            if barren > 0 && barren >= p.barren_pause_runs {
                reasons.push(format!(
                    "barren_rate:{barren}/{}",
                    f.fleet.host_recent.len()
                ));
            }
            if f.fleet.host_ok_24h == 0 && f.running_writers > 0 {
                reasons.push("canary_in_progress".into());
            }
        }
    }
    if limit.is_some_and(|n| f.running_writers >= n) {
        reasons.push("max_writers".into());
    }
    if let Some(budget) = p.token_budget_per_hour {
        let used = f.fleet.tokens_last_hour;
        if let Some(why) = &f.fleet.total_unknown {
            reasons.push(format!("token_total_unknown: {why}"));
        } else if used >= budget {
            reasons.push(format!("token_budget:{used}/{budget}"));
        }
    }
    if f.free_ram_bytes < p.ram_per_run_bytes {
        reasons.push("ram".into());
    }
    if f.free_disk_bytes < p.disk_floor_bytes {
        reasons.push("disk".into());
    }
    if quota_stale.is_none()
        && f.quota_remaining_percent
            .is_some_and(|q| (0.0..=100.0).contains(&q) && q <= p.quota_floor_percent)
    {
        reasons.push("provider_quota".into());
    }
    reasons
}

impl Policy {
    /// Parse the policy used by both the feeder and the settings publisher.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let policy: Self = toml::from_str(text).map_err(|_| "invalid policy")?;
        let mut models = BTreeSet::new();
        if !policy.writer_models.iter().all(|entry| {
            !entry.model.trim().is_empty()
                && !entry.quota_provider.trim().is_empty()
                && (0.0..100.0).contains(&entry.remaining_floor_percent)
                && models.insert(&entry.model)
        }) {
            return Err("invalid writer model order".into());
        }
        Ok(policy)
    }

    /// Numeric limits that feeder admission requires before it can start work.
    pub(crate) fn valid_limits(&self) -> bool {
        (0.0..100.0).contains(&self.quota_floor_percent)
            && (0.0..=100.0).contains(&self.cpu_pressure_max_percent)
            && self.facts_max_age_seconds >= 0
            && (0..=usage_evidence::MAX_AGE_SECONDS).contains(&self.quota_max_age_seconds)
            && (0..=usage_evidence::MAX_AGE_SECONDS).contains(&self.quota_facts_max_age_seconds)
            && self.ram_per_run_bytes != 0
            && self.disk_floor_bytes != 0
            && self.estimate_tokens != 0
            && (1..=MAX_BATCH_ITEMS).contains(&self.batch_max_items)
            && (1..=50).contains(&self.barren_window_runs)
            && (1..=self.barren_window_runs).contains(&self.barren_pause_runs)
            && (1..=50).contains(&self.barren_family_pause_runs)
    }
}

/// The writer cap the policy lists for `host`: the entry under exactly the name that came in,
/// else the entry of its canonical identity, else an entry under a former name or an alias (the
/// smallest of several), else the first DNS label. `None` for a host the policy does not list.
pub fn writer_limit(host: &str, p: &Policy) -> Option<usize> {
    let canonical = canonical_host(host, p);
    p.max_writers
        .get(host)
        .or_else(|| p.max_writers.get(&canonical))
        // A policy file on a computer may still key it by a former name.
        .or_else(|| {
            p.max_writers
                .iter()
                .filter(|(name, _)| same_host(name, &canonical, p))
                .map(|(_, limit)| limit)
                .min()
        })
        .or_else(|| {
            p.max_writers
                .get(canonical.split('.').next().unwrap_or(&canonical))
        })
        .copied()
}
