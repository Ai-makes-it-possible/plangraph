//! Timer-driven activity boundaries. Selection/admission/briefs are pure;
//! spawn is an effectful activity behind `Launch` (including compensating release).
mod adapters;
mod batch_admission;
pub use batch_admission::run as admit_batch;
mod attempts;
pub use attempts::Fleet;
mod backlog;
mod backoff;
mod capacity;
mod deadline;
mod dry_decision;
mod form;
mod host_names;
mod kill_switch;
mod lanes;
pub(crate) mod notices;
pub(crate) mod pool;
pub(crate) mod quota;
mod receipts;
mod run;
mod runtime;
mod scope;
mod selection;
pub(crate) mod shadow;
mod sources;
mod specs;
mod start_disk;
mod windows_ram;
mod workflow;
pub(crate) use adapters::{quota_export_history, KEEPER_TIMEOUT, MERGE_INDEX_EXPIRED};
pub use adapters::{CallError, Env, SlowKeeper, Transport};
pub(crate) use deadline::request_limit;
pub use form::run as form_batches;
pub use host_names::{by_current_name, canonical_host, host_id, same_host};
pub use quota::run_status as quota_status;
pub use run::Run;
pub use runtime::{run, run_mechanical_tick};
pub use selection::{decode_task, pick, pick_batch, prepare_ready, validate_ready};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
pub use specs::with_spec_write_sets;
pub use start_disk::{builds_to_come, next_drives};
use std::collections::BTreeMap;
pub use workflow::{tick, ClaimError, SpawnError};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Task {
    pub key: String,
    #[serde(default, deserialize_with = "null_default")]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub done_criteria: Value,
    #[serde(default, deserialize_with = "null_default")]
    pub files: Vec<String>,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(flatten)]
    pub fields: BTreeMap<String, Value>,
}

/// Maximum explicit writer roster accepted by spawn admission.
pub const MAX_BATCH_ITEMS: usize = batch_admission::MAX_ITEMS;
pub const TICK_WORK_SECS: u64 = 60;
pub const TICK_LAUNCH_SECS: u64 = 80;
pub const TICK_DEADLINE_SECS: u64 = 100;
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
            cpu_pressure_max_percent: 50.0,
            facts_max_age_seconds: 300,
            estimate_tokens: 100_000,
            tick_budget_seconds: TICK_WORK_SECS,
            batch_max_items: 6,
            barren_window_runs: 6,
            barren_pause_runs: 4,
            barren_family_pause_runs: 3,
            landing_backlog_max: None,
        }
    }
}

fn null_default<'de, D, T>(de: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(de)?.unwrap_or_default())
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
    if !p.quota_floor_percent.is_finite()
        || !(0.0..100.0).contains(&p.quota_floor_percent)
        || !(0.0..=100.0).contains(&p.cpu_pressure_max_percent)
        || p.facts_max_age_seconds < 0
        || p.quota_max_age_seconds < 0
        || p.quota_facts_max_age_seconds < 0
        || p.ram_per_run_bytes == 0
        || p.disk_floor_bytes == 0
        || p.estimate_tokens == 0
        || !(1..=MAX_BATCH_ITEMS).contains(&p.batch_max_items)
        || !(1..=50).contains(&p.barren_window_runs)
        || !(1..=p.barren_window_runs).contains(&p.barren_pause_runs)
        || !(1..=50).contains(&p.barren_family_pause_runs)
    {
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
                .filter(|(name, _)| canonical_host(name, p) == canonical)
                .map(|(_, limit)| limit)
                .min()
        })
        .or_else(|| {
            p.max_writers
                .get(canonical.split('.').next().unwrap_or(&canonical))
        })
        .copied()
}

pub fn brief(item: &Task, house_rules: &str) -> String {
    let done = item
        .done_criteria
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| item.done_criteria.to_string());
    let metadata: BTreeMap<_, _> = [
        "pr",
        "pr_url",
        "pr_number",
        "pull_request",
        "open_pr",
        "ci_fix",
    ]
    .into_iter()
    .filter_map(|k| item.fields.get(k).map(|v| (k, v)))
    .collect();
    format!("Plan item: {}\nTitle: {}\n\n{}\n\nDone criteria:\n{}\n\nFiles:\n{}\n\nNotes:\n{}\n\nTask metadata:\n{}\n\n{}\n",
        item.key,item.title,item.description.as_deref().unwrap_or(""),done,item.files.join("\n"),
        item.fields.get("note").and_then(Value::as_str).unwrap_or(""),serde_json::to_string(&metadata).expect("JSON values"),
        house_rules.replace("{{item_key}}",&item.key).trim())
}

const WRITER_LEG: &str = "native-codex";

/// Create the base card for the feeder's native writer leg.
pub fn card(item: &Task, repo: &str, review_dir: &str, policy: &Policy) -> Value {
    json!({"run_kind":WRITER_LEG, "repo":repo,
        "item_key":item.key, "review_dir":review_dir, "estimate_tokens":policy.estimate_tokens, "files":item.files})
}

/// HTTP claim result carries its epoch through compensation; no priority writes.
pub trait Launch {
    fn time_left(&self) -> bool {
        true
    }
    /// Whether the drives take one more writer beside `runs`, asked before every start: the
    /// build drive it would use, or the refusal. The default has no drives to ask.
    fn may_start(
        &mut self,
        _runs: &[Run],
        _policy: &Policy,
    ) -> Result<Option<std::path::PathBuf>, String> {
        Ok(None)
    }
    fn claim(&mut self, key: &str) -> Result<u64, ClaimError>;
    fn start(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
    ) -> Result<Value, String>;
    /// A failed start reports whether the spawner could already own the claims.
    fn start_with_ownership(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
    ) -> Result<Value, (String, bool)> {
        self.start(card, brief, claims)
            .map_err(|error| (error, false))
    }
    /// Reserve the status file of one launch exclusively and return its path. `wanted` is the
    /// preferred path; the result is unique among every launch that shares the review
    /// directory. The default has no shared directory to arbitrate and keeps `wanted`.
    fn allocate_status(&mut self, wanted: &str) -> Result<String, String> {
        Ok(wanted.into())
    }
    fn release(&mut self, key: &str, epoch: u64) -> Result<(), String>;
    /// Share the compensation window with the other outstanding original claims.
    fn release_pending(&mut self, key: &str, epoch: u64, _pending: u32) -> Result<(), String> {
        self.release(key, epoch)
    }
    /// Recheck claimed members against committed prerequisites before launch.
    fn parked(&mut self, _claims: &BTreeMap<String, u64>) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    /// Reserve one start of every claimed member, or none; the rows name the members held back.
    fn reserve(&mut self, _claims: &BTreeMap<String, u64>) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    /// Settle the reservation of a start that failed before the spawner was asked.
    fn abandon(&mut self, _claims: &BTreeMap<String, u64>, _reason: &str) {}
    /// After `key` is claimed: the key of another claimed item (outside `batch`) whose files
    /// overlap `files`. The claimant yields to any such claim, so two hosts claiming at once
    /// never both keep overlapping files. The default has no shared registry to ask.
    fn rival(
        &mut self,
        _key: &str,
        _files: &[String],
        _batch: &[String],
    ) -> Result<Option<String>, String> {
        Ok(None)
    }
}
pub fn spawn(card: &Value, brief: &str, claim: &mut impl Launch) -> Result<Value, SpawnError> {
    let key = card["item_key"]
        .as_str()
        .ok_or_else(|| SpawnError::Start("card missing item_key".into()))?;
    let epoch = claim.claim(key).map_err(SpawnError::Claim)?;
    let claims = BTreeMap::from([(key.to_owned(), epoch)]);
    let started = match claim.reserve(&claims) {
        Ok(held) if held.is_empty() => claim.start_with_ownership(card, brief, &claims),
        Ok(held) => Err((
            format!("start budget refused: {}", held[0]["reason"]),
            false,
        )),
        Err(error) => Err((format!("start budget unavailable: {error}"), false)),
    };
    match started {
        Ok(run) => Ok(run),
        Err((e, true)) => Err(SpawnError::Start(format!(
            "spawn outcome uncertain; claims retained: {e}"
        ))),
        Err((e, false)) => match claim.release(key, epoch) {
            Ok(()) => Err(SpawnError::Start(format!(
                "spawn failed; claim released: {e}"
            ))),
            Err(release) => Err(SpawnError::Start(format!(
                "spawn failed: {e}; release failed: {release}"
            ))),
        },
    }
}

/// Dry run stops before the first write, including before claim and artifact creation.
pub fn dispatch(
    dry_run: bool,
    card: &Value,
    brief: &str,
    launch: &mut impl Launch,
) -> Result<Value, SpawnError> {
    if dry_run {
        Ok(json!({"decision":"would_spawn", "card":card, "brief":brief}))
    } else {
        spawn(card, brief, launch).map(decided)
    }
}
/// Reserve, lose the dispatch to the transport, then settle: by recovery after a kill, or by the
/// launch itself under a cutoff the transport can outwait. For a test against the journal.
#[cfg(test)]
pub(crate) fn settle_unstarted(
    keeper: impl Transport,
    state: &std::path::Path,
    claims: &BTreeMap<String, u64>,
    killed: bool,
    before_settling: impl FnOnce(),
) {
    let refusals = backoff::reserve(&keeper, state, "alpha", claims, None).unwrap();
    assert!(refusals.is_empty(), "{refusals:?}");
    if killed {
        backoff::dispatch(&keeper, state, claims, "status", None, &mut false).unwrap_err();
        before_settling();
        backoff::reconcile(&keeper, state, &[], None);
    } else {
        let launch = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let hard = launch + std::time::Duration::from_secs(60);
        let work = launch;
        let _cutoff = deadline::Deadlines { work, launch, hard }.install();
        let mut late = adapters::Adapters {
            keeper,
            env: &Env::new(),
            repo: state.into(),
            state: state.into(),
            host: "alpha".into(),
        };
        let card = json!({});
        Launch::start_with_ownership(&mut late, &card, "", claims).unwrap_err();
    }
}

/// The row of a launched run: queued, unknown and planned receipts stay pending.
pub(crate) fn decided(run: Value) -> Value {
    let decision = if matches!(
        run["status"].as_str(),
        Some("queued" | "unknown" | "planned")
    ) {
        "pending"
    } else {
        "spawned"
    };
    json!({"decision":decision, "run":run})
}
