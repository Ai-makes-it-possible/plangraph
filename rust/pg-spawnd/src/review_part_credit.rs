//! Bind measured split-review outcomes to their original Keeper items and dispatch the durable bundle.
use crate::{
    checked_run_result::{sha256, REFERENCE},
    placement::Args,
    review_part_keeper::Dispatcher,
};
use pg_worker_core::{
    lockfile::lock_private,
    review_split::{
        measure_review_patches_and_ownership, part_delivery_id, required_review_leg,
        unquoted_lines, ReviewManifest, ReviewOwnership, ReviewPathOwnership, ReviewPlan,
        ReviewReaderEdge, REQUIRED_SEATS,
    },
    run::record_io::{atomic_write_private, ensure_private_dir},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(crate) struct Admission {
    repository: String,
    membership: ReviewOwnership,
    bindings: BTreeMap<String, Binding>,
    unmatched: BTreeSet<String>,
    integration: BTreeMap<usize, Vec<ReviewReaderEdge>>,
    proof_root: PathBuf,
    url: String,
    dispatcher: Dispatcher,
}

pub(crate) enum AdmissionAttempt {
    Disabled,
    Bound(Admission),
    Refused(String),
}

#[derive(Deserialize, Serialize, Clone)]
struct Binding {
    key: String,
    head: String,
    epoch: u64,
    round: u64,
}

#[derive(Clone, Serialize)]
struct Finding {
    severity: String,
    path: String,
    line: u64,
    description: String,
}

struct Vote {
    outcome: Value,
    findings: Vec<(Finding, BTreeSet<String>)>,
    holds: BTreeSet<String>,
    family: String,
    index: usize,
    run: String,
    attempt: u64,
    record_digest: String,
    delivery_digest: String,
}

/// Capture the original Keeper bindings before any active assignment starts.
pub(crate) fn admit(
    args: &Args,
    cwd: &Path,
    plan: &ReviewPlan,
    deadline: Instant,
) -> Result<AdmissionAttempt, String> {
    let Some(proof_root) = std::env::var_os("PG_PART_REVIEW_PROOF_ROOT").map(PathBuf::from) else {
        return Ok(AdmissionAttempt::Disabled);
    };
    let dispatcher = match Dispatcher::configured() {
        Ok(dispatcher) => dispatcher,
        Err(error) => return Ok(AdmissionAttempt::Refused(error)),
    };
    if !proof_root.is_absolute() {
        return Err("invalid part review proof root".into());
    }
    let url = std::env::var("PG_URL").map_err(|_| "Keeper service URL unavailable")?;
    let repository = crate::checked_run_result::repository(&args["card"], cwd)
        .ok_or("split review repository is unregistered")?;
    let manifest = &plan.manifest;
    let path_scope = crate::review_part_scope::scoped_paths(&args["card"]["diff_ref"])
        .map_err(|error| error.into_error_data().message.to_string())?;
    let (_, membership) = measure_review_patches_and_ownership(
        cwd,
        &manifest.base,
        &manifest.head,
        path_scope.as_deref(),
    )?;
    let measured: BTreeSet<_> = membership.values().flat_map(owners).collect();
    let card = &args["card"];
    let requested: BTreeSet<_> = card["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&card["item_key"]))
        .filter_map(Value::as_str)
        .collect();
    if requested.is_empty() || !measured.is_subset(&requested) {
        return Err("requested items differ from measured split review ownership".into());
    }
    for path in membership.keys() {
        if !manifest
            .parts
            .iter()
            .any(|part| !is_integration(part.name.as_deref()) && part.paths.contains(path))
        {
            return Err("split review manifest omits a measured path".into());
        }
    }
    let unmatched = requested
        .difference(&measured)
        .map(|key| (*key).to_owned())
        .collect();
    let mut bindings = BTreeMap::new();
    let mut gap = None;
    for key in measured.iter().copied() {
        let output = dispatcher.invoke(&["part-credit-context", &url, key], Some(deadline));
        if Instant::now() >= deadline {
            let unchecked = measured.range(key..).copied().collect::<Vec<_>>();
            return Ok(AdmissionAttempt::Refused(format!(
                "Keeper context deadline expired; not checked: {}",
                unchecked.join(", "),
            )));
        }
        let result = match output {
            Ok(output) => {
                if let Some(message) = dispatcher.admission_refusal(&output) {
                    return Ok(AdmissionAttempt::Refused(message));
                }
                parse_binding(output, key, &manifest.head)
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(binding) => {
                bindings.insert(key.to_owned(), binding);
            }
            Err(error) => {
                gap.get_or_insert(error);
            }
        }
    }
    if let Some(error) = gap {
        return Err(error);
    }
    Ok(AdmissionAttempt::Bound(Admission {
        repository,
        membership,
        bindings,
        unmatched,
        integration: plan.integration.clone(),
        proof_root,
        url,
        dispatcher,
    }))
}

/// Bind a context only to the item and head used to measure the review.
fn parse_binding(output: std::process::Output, key: &str, head: &str) -> Result<Binding, String> {
    let binding: Binding = serde_json::from_slice(&outbox_stdout(output)?)
        .map_err(|_| "Keeper part binding is malformed")?;
    if binding.key != key || binding.head != head {
        return Err("Keeper part binding differs from the measured range".into());
    }
    Ok(binding)
}

/// Publish the full checked pair before enqueueing any Keeper delivery.
pub(crate) fn publish(
    state: &Path,
    admission: Admission,
    group: &mut Value,
    delivered: &BTreeMap<String, usize>,
) -> Result<(), String> {
    let manifest: ReviewManifest = serde_json::from_value(group["manifest"].clone())
        .map_err(|_| "invalid part review manifest")?;
    let manifest_digest = manifest.digest();
    if group["manifest_digest"] != manifest_digest || group["verdict"] == "NOREVIEW" {
        return Err("split review did not deliver a bound verdict".into());
    }
    let seats = group["seats"]
        .as_array()
        .ok_or("missing active part assignments")?;
    let mut votes = delivered
        .iter()
        .map(|(run, index)| {
            let observed = seats
                .iter()
                .find(|seat| seat["run_id"] == run.as_str())
                .ok_or("validated part assignment is missing")?;
            vote(state, observed, &admission, &manifest, *index)
        })
        .collect::<Result<Vec<_>, _>>()?;
    votes.sort_by(|a, b| (&a.family, a.index).cmp(&(&b.family, b.index)));
    let roster = votes.iter().map(|row| json!({"family":row.family,"index":row.index+1,"run_id":row.run,
        "attempt_id":row.attempt,"record_digest":row.record_digest,"delivery_digest":row.delivery_digest}))
        .collect::<Vec<_>>();
    let membership = json!({"version":1,"repository":admission.repository,"base":manifest.base,
        "head":manifest.head,"manifest_digest":manifest_digest,"paths":admission.membership,
        "integration":admission.integration,
        "bindings":admission.bindings});
    let roster_digest = hash(&roster)?;
    let membership_digest = hash(&membership)?;
    let identity = hash(&json!([
        admission.repository,
        manifest.base,
        manifest.head,
        manifest_digest,
        roster_digest
    ]))?;
    let (requests, holds) = requests_for(
        &admission,
        &manifest,
        &votes,
        &manifest_digest,
        &membership_digest,
        &roster_digest,
    )?;
    let directory = state.join("review-parts").join(&identity);
    ensure_private_dir(&directory).map_err(|_| "cannot create private review history")?;
    let _lock = lock_private(&directory.join("publish.lock"), Duration::from_secs(2))
        .map_err(|_| "part review history is busy")?;
    let full = serde_json::to_vec(&json!({"version":1,"key":identity,"membership":membership,"roster":roster,
        "manifest":manifest,"checked_results":votes.iter().map(|row| &row.outcome).collect::<Vec<_>>(),
        "requests":requests,"holds":holds,"reuse_manifest":group["reuse_manifest"]})).map_err(|_| "cannot encode part review history")?;
    let compact = json!({"version":1,"key":identity,"locator":"full.json","digest":sha256(&full)});
    immutable(&directory.join("full.json"), &full)?;
    immutable(
        &directory.join("compact.json"),
        &serde_json::to_vec(&compact).unwrap(),
    )?;
    let bytes =
        serde_json::to_vec(&requests).map_err(|_| "cannot encode reconciliation requests")?;
    immutable(&directory.join("requests.json"), &bytes)?;
    let proof = admission
        .proof_root
        .join(format!("{roster_digest}-{membership_digest}.json"));
    immutable(&proof, &bytes)?;
    group["part_credit_history"] = compact;
    if !holds.is_empty() {
        group["part_credit_gap"] = json!({"kind":"item_review_unresolved","items":holds});
    }
    drop(_lock);
    if requests.is_empty() {
        return Ok(());
    }
    let bundle = directory
        .to_str()
        .ok_or("part credit directory must be UTF-8")?;
    let output = admission
        .dispatcher
        .invoke(&["part-credit", &admission.url, bundle], None)?;
    let receipts: Vec<Value> = serde_json::from_slice(&outbox_stdout(output)?)
        .map_err(|_| "Keeper returned invalid part receipts")?;
    let refused: Vec<_> = receipts
        .iter()
        .filter(|row| row["result"] != "ok")
        .collect();
    if !refused.is_empty() {
        group["part_credit_gap"] =
            json!({"kind":"item_delivery_unsettled","items":holds,"deliveries":refused});
    }

    Ok(())
}

/// Resolve one delivered roster member through the checked terminal reader.
fn vote(
    state: &Path,
    record: &Value,
    admission: &Admission,
    manifest: &ReviewManifest,
    index: usize,
) -> Result<Vote, String> {
    let run = record["run_id"]
        .as_str()
        .ok_or("missing delivered source run")?;
    // A reused seat in the compact join can omit terminal fields. Its checked
    // reference still has to match the immutable original owner record.
    let current = crate::records::read_local_record(state, run)
        .map_err(|_| "delivered owner record is unavailable")?;
    for key in ["head_sha", "host", "generation", "review_group", REFERENCE] {
        if current[key] != record[key] {
            return Err("delivered source changed after join evaluation".into());
        }
    }
    let attempt = current[REFERENCE]["attempt"]
        .as_u64()
        .ok_or("missing checked part attempt")?;
    let bytes = crate::result_owner::local_bytes(state, &current)?;
    let outcome: Value =
        serde_json::from_slice(&bytes).map_err(|_| "checked result is malformed")?;
    let scope = &outcome["part"];
    let part = manifest
        .parts
        .get(index)
        .ok_or("delivered part index is outside its manifest")?;
    if outcome["repository"] != admission.repository
        || outcome["base"] != manifest.base
        || scope["patch_digest"] != part.digest
        || scope["paths"] != json!(part.paths)
    {
        return Err("checked result differs from its delivered part".into());
    }
    let leg = record["chosen_leg"]["id"]
        .as_str()
        .and_then(required_review_leg)
        .ok_or("delivered part leg is outside the required chain")?;
    if !outcome["witness"]["family"]
        .as_str()
        .is_some_and(|family| leg.matches_family(family))
    {
        return Err("delivered part serving family differs from its required leg".into());
    }
    let run = outcome["run_id"]
        .as_str()
        .ok_or("missing delivered source run")?
        .to_owned();
    let answer = outcome["answer"]
        .as_str()
        .ok_or("missing delivered source answer")?;
    let (findings, holds) = attribution(admission, index, part, answer, &outcome["verdict"]);
    let record_digest = sha256(&bytes);
    let delivery_digest = hash(&json!([
        scope["manifest_digest"],
        scope["index"],
        scope["patch_digest"],
        scope["seat_group"],
        run,
        attempt,
        &record_digest
    ]))?;
    Ok(Vote {
        outcome,
        findings,
        holds,
        family: leg.family.into(),
        index,
        run,
        attempt,
        record_digest,
        delivery_digest,
    })
}

#[path = "review_part_credit_attribution.rs"]
mod attribution;
use attribution::{attribution, is_integration, owners, requests_for};

/// Hash a compact serialization of an ordered record.
fn hash(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_vec(value)
        .map(|bytes| sha256(&bytes))
        .map_err(|_| "part evidence cannot be serialized".into())
}

/// Keep generation artifacts immutable and refuse an existing conflicting publication.
fn immutable(path: &Path, bytes: &[u8]) -> Result<(), String> {
    match std::fs::read(path) {
        Ok(existing) if existing == bytes => Ok(()),
        Ok(_) => Err("part review generation has conflicting evidence".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if !path.parent().is_some_and(Path::is_dir) {
                return Err("part review proof directory is unavailable".into());
            }
            atomic_write_private(path, bytes)
                .map_err(|_| "part review artifact could not be committed".into())
        }
        Err(_) => Err("part review artifact is unreadable".into()),
    }
}

/// Require a successful response before decoding a binding or delivery receipt.
fn outbox_stdout(output: std::process::Output) -> Result<Vec<u8>, String> {
    if !output.status.success() {
        return Err("Keeper part outbox refused reconciliation".into());
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An interrupted proof publication leaves no advertised replay locator.
    #[test]
    fn review_part_credit_history_requires_the_complete_generation() {
        let root = tempfile::tempdir().unwrap();
        let manifest: ReviewManifest = serde_json::from_value(json!({
            "base":"a".repeat(40),"head":"b".repeat(40),"parts":[]
        }))
        .unwrap();
        let mut group = json!({"manifest":manifest,"manifest_digest":manifest.digest(),"verdict":"PENDING","seats":[]});
        let admission = Admission {
            repository: "demo".into(),
            membership: Default::default(),
            bindings: Default::default(),
            unmatched: Default::default(),
            integration: Default::default(),
            proof_root: root.path().join("unavailable"),
            url: String::new(),
            dispatcher: Dispatcher::default(),
        };
        assert_eq!(
            publish(root.path(), admission, &mut group, &BTreeMap::new()).unwrap_err(),
            "part review proof directory is unavailable"
        );
        assert!(group.get("part_credit_history").is_none());
    }
}
