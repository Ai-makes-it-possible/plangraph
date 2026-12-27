//! Filter and sample candidates for the compatibility seat launcher.
use super::super::live::candidate;
use pg_worker_core::admission::{ledger, live, Choice, RunClass};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
pub(super) struct Request {
    pub(super) role: String,
    pub(super) local: Option<String>,
    pub(super) local_refusal: Option<String>,
    pub(super) remotes: BTreeMap<String, Option<String>>,
    pub(super) checkout: Option<PathBuf>,
    pub(super) preview: bool,
    pub(super) key: Value,
    pub(super) previous: Option<String>,
    #[serde(default)]
    pub(super) remote_first: bool,
    #[serde(default)]
    pub(super) dispatch_attempt: Option<String>,
    #[serde(default)]
    pub(super) local_memory: Option<(u64, u64)>,
}

impl Request {
    /// Read the card from the adapter's dispatch key.
    fn card(&self) -> &Value {
        &self.key[0]
    }

    /// A workspace review starts on a build-capable worker.
    fn workspace_review(&self) -> bool {
        let card = self.card();
        self.role == "review"
            && (card["review_workspace"] == true
                || card["repository_review_required"] == true && !card["diff_ref"].is_null())
    }

    /// The native writer has a separate per-host place limit.
    fn native_writer(&self) -> bool {
        self.card()["run_kind"] == "native-codex"
    }
}

/// Resolve the current checkout basis without inheriting Git overrides from the caller.
pub(super) fn checkout_head(checkout: &Path) -> Option<String> {
    let mut git = std::process::Command::new("git");
    git.current_dir(checkout)
        .args(["rev-parse", "--verify", "HEAD"]);
    let head = pg_worker_core::host_command::output(&mut git, Duration::from_secs(2)).ok()?;
    Some(String::from_utf8(head).ok()?.trim().into())
}

/// Use the registry's per-role ramp, preserving caller restrictions without probing denied hosts.
pub(super) fn choose(
    state: &Path,
    request: &Request,
    registry: &pg_worker_core::hosts::HostRegistry,
    registry_path: &Path,
    id: Option<&str>,
) -> Result<Choice, String> {
    let workspace = request.workspace_review();
    let class = match request.role.as_str() {
        "implement" | "check" => RunClass::Writer,
        "review" if workspace => RunClass::ReviewerBuild,
        "review" => RunClass::Reviewer,
        "research" => RunClass::Research,
        "orchestrate" => RunClass::SessionOrchestrate,
        _ => return Err("unknown managed placement role".into()),
    };
    let local = registry.self_host();
    if Some(local.id.as_str()) != request.local.as_deref() {
        return Err("managed placement origin does not match the local registry".into());
    }
    let hosts = std::iter::once((local.id.as_str(), request.local_refusal.as_deref())).chain(
        request
            .remotes
            .iter()
            .map(|(name, refusal)| (name.as_str(), refusal.as_deref())),
    );
    let mut candidates = Vec::new();
    let mut denied = BTreeMap::new();
    let mut hosts: Vec<_> = hosts.collect();
    hosts.sort_by_key(|(name, _)| registry.hosts.iter().position(|host| host.id == *name));
    for (name, refusal) in hosts {
        let host = registry
            .resolve(name)
            .ok_or("unknown managed placement candidate")?;
        let refusal = refusal.or_else(|| {
            (workspace && (host.orchestration_only || host.inventory_only()))
                .then_some("review workspace requires a registered worker host")
        });
        if let Some(refusal) = refusal {
            denied.insert(host.id.clone(), refusal.to_owned());
        } else {
            let mut entry = candidate(host);
            entry.last_resort = request.remote_first && host.id == local.id;
            candidates.push(entry);
        }
    }
    let fleet = live::Fleet::new(state, registry, &candidates);
    let mut input = fleet
        .read(|id| live::local_probe(id, request.checkout.as_deref(), registry_path))
        .map_err(|e| e.to_string())?
        .request(class);
    for reading in &mut input.hosts {
        // Remote roles still require an explicit registry entry. On the origin a
        // last-resort development role may use its configured ramp and live limits.
        if request.remote_first
            && reading.host == local.id
            && !local.inventory_only()
            && matches!(
                class,
                RunClass::Writer | RunClass::Reviewer | RunClass::Research
            )
            && reading.probe_error.is_none()
        {
            let limits = request.local_memory.filter(|(ramp, _)| *ramp > 0);
            reading.ramp_mb = reading
                .ramp_mb
                .or(limits.map(|(ramp, _)| ramp))
                .or_else(|| local.warmup.ramp_mb.values().copied().max());
            if let Some((_, floor)) = limits {
                reading.mem_floor_mb = reading.mem_floor_mb.max(floor);
            }
            reading.placement_open = reading.ramp_mb.is_some();
        }
        if request.native_writer()
            && reading.placement_open
            && reading.writer_places.is_some_and(|places| {
                places == 0
                    || reading
                        .writers_running
                        .is_some_and(|running| running >= places)
            })
        {
            reading.placement_open = false;
            reading.writer_occupancy_refusal = Some("no_writer_place".into());
        }
    }
    let mut choice = match id {
        Some(id) => live::commit(state, input, id, None),
        None => ledger::preview(state, &mut input),
    }
    .map_err(|e| e.to_string())?;
    for (host, reason) in denied {
        choice
            .refusals
            .push(pg_worker_core::admission::Refusal { host, reason });
    }
    Ok(choice)
}

/// Pass only the receipt fields the launcher needs, including specific no-host evidence.
pub(super) fn placement(
    choice: Choice,
    reservation_id: Option<&str>,
    attempt: Option<&str>,
) -> Value {
    let mut result = json!({"host":choice.host, "reason":reason(&choice), "free_mb":choice.free_mb,
        "reservation_id":reservation_id, "reservation_attempt":attempt});
    if choice.host.is_none()
        && choice
            .refusals
            .iter()
            .any(|row| row.reason == "no_writer_place")
    {
        result["wait_for_writer_place"] = json!(true);
    }
    result
}

/// Combine the fleet verdict and per-host reasons for a refusal receipt.
fn reason(choice: &Choice) -> String {
    if choice.host.is_none() {
        let reasons = choice
            .refusals
            .iter()
            .map(|row| format!("{}: {}", row.host, row.reason))
            .collect::<Vec<_>>()
            .join("; ");
        format!("{}; {reasons}", choice.reason)
    } else {
        choice.reason.clone()
    }
}

/// A terminal admission decline carries the reason and never starts a harness.
pub(super) fn refusal(request: &Request, reason: &str) -> Value {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    let mut receipt = json!({
        "run_id":pg_worker_core::run::record::new_run_id(), "started":time,
        "role":request.role, "status":"refused", "exit_code":2, "reason":reason, "error":reason,
        "placement":{"host":null, "free_mb":null, "reason":reason}
    });
    let card = request.card();
    if card.is_object() {
        receipt["card_hash"] = json!(pg_spawnd::pyjson::card_hash(card));
        if let Some(head) = card["diff_ref"]["head"]
            .as_str()
            .filter(|head| !head.is_empty())
        {
            receipt["diff_head"] = json!(head);
        }
    }
    if request.native_writer() {
        receipt["run_kind"] = json!("native-codex");
        receipt["ended"] = json!(time);
    }
    json!({"receipt":receipt})
}
