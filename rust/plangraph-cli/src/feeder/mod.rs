//! Timer-driven activity boundaries. Selection/admission/briefs are pure;
//! spawn is an effectful activity behind `Launch` (including compensating release).
mod adapters;
mod batch_admission;
pub use batch_admission::run as admit_batch;
pub use claim_heartbeat::run as claim_heartbeat;
mod attempts;
pub use attempts::Fleet;
mod backlog;
mod backoff;
mod capacity;
mod claim_heartbeat;
mod deadline;
mod dry_decision;
mod form;
mod grant;
mod host_names;
mod kill_switch;
mod lanes;
mod launch;
mod launch_text;
pub(crate) mod live;
pub(crate) mod no_progress;
pub(crate) mod notices;
mod picks;
pub(crate) mod places;
pub(crate) mod pool;
pub(crate) mod quota;
mod quota_publish;
mod read_only_ssh;
mod receipts;
mod records;
mod run;
mod runtime;
mod scope;
mod selection;
pub(crate) mod shadow;
mod sources;
pub(crate) use sources::names_policy;
mod specs;
mod start_disk;
pub(crate) mod start_record;
mod windows_ram;
mod workflow;
mod writer_order;
pub(crate) use adapters::{
    quota_export_history, waiting_reviews, KEEPER_TIMEOUT, MERGE_INDEX_EXPIRED, MERGE_INDEX_RUNNING,
};
pub use adapters::{CallError, Env, SlowKeeper, Transport};
pub(crate) use deadline::request_limit;
pub use form::run as form_batches;
pub use host_names::{
    by_current_name, canonical_host, host_id, known_names, names_of, same_host, KnownNames,
    FORMER_HOST_NAMES,
};
pub use launch::Launch;
pub use launch_text::card;
pub use writer_order::WriterBudget;
mod policy;
pub use policy::{admit, refusals, writer_limit, Admission, HostFacts, Policy};
pub use quota::run_status as quota_status;
#[cfg(unix)]
pub use read_only_ssh::run_as_ssh;
pub use run::Run;
pub use runtime::{run, run_mechanical_tick};
pub use selection::{decode_task, pick, pick_batch, prepare_ready, validate_ready};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
pub use shadow::record_refused_tick;
pub use specs::with_spec_write_sets;
pub use start_disk::{builds_to_come, may_start, next_drives, NoStart};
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
fn null_default<'de, D, T>(de: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(de)?.unwrap_or_default())
}

const BRIEF_METADATA: [&str; 6] = [
    "pr",
    "pr_url",
    "pr_number",
    "pull_request",
    "open_pr",
    "ci_fix",
];

/// Render the Keeper assignment, its spec write set and the writer's house rules.
pub fn brief(item: &Task, house_rules: &str) -> String {
    let done = item
        .done_criteria
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| item.done_criteria.to_string());
    let metadata: BTreeMap<_, _> = BRIEF_METADATA
        .into_iter()
        .filter_map(|k| item.fields.get(k).map(|v| (k, v)))
        .collect();
    format!("Plan item: {}\nTitle: {}\n\n{}\n\nDone criteria:\n{}\n\nFiles:\n{}\n\nNotes:\n{}\n\nTask metadata:\n{}\n\n{}\n",
        item.key,item.title,item.description.as_deref().unwrap_or(""),done,item.files.join("\n"),
        item.fields.get("note").and_then(Value::as_str).unwrap_or(""),serde_json::to_string(&metadata).expect("JSON values"),
        house_rules.replace("{{item_key}}",&item.key).trim())
}

const WRITER_LEG: &str = "native-codex";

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
        backoff::reconcile(&keeper, state, &[], None, None);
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
            gate: None,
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
