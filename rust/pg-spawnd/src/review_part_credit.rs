//! Bind measured split-review outcomes to their original Keeper items and dispatch the durable bundle.
use crate::{
    checked_run_result::{sha256, REFERENCE},
    placement::Args,
};
use pg_worker_core::{
    host_command,
    lockfile::lock_for,
    review_split::{
        measure_review_patches_and_ownership, required_review_leg, unquoted_lines, ReviewManifest,
        ReviewOwnership, ReviewPathOwnership, REQUIRED_SEATS,
    },
    run::record_io::{atomic_write_private, ensure_private_dir},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub(crate) struct Admission {
    repository: String,
    membership: ReviewOwnership,
    bindings: BTreeMap<String, Binding>,
    proof_root: PathBuf,
    url: String,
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
    findings: Vec<Finding>,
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
    manifest: &ReviewManifest,
) -> Result<Option<Admission>, String> {
    let Some(proof_root) = std::env::var_os("PG_PART_REVIEW_PROOF_ROOT").map(PathBuf::from) else {
        return Ok(None);
    };
    if !proof_root.is_absolute() {
        return Err("invalid part review proof root".into());
    }
    let url = std::env::var("PG_URL").map_err(|_| "Keeper service URL unavailable")?;
    let repository = crate::checked_run_result::repository(&args["card"], cwd)
        .ok_or("split review repository is unregistered")?;
    let (_, membership) =
        measure_review_patches_and_ownership(cwd, &manifest.base, &manifest.head, None)?;
    let measured: BTreeSet<_> = membership
        .values()
        .map(|owner| match owner {
            ReviewPathOwnership::Owned(item) => Ok(item.as_str()),
            ReviewPathOwnership::Ambiguous { .. } => Err("split review ownership is ambiguous"),
        })
        .collect::<Result<_, _>>()?;
    let card = &args["card"];
    let requested: BTreeSet<_> = card["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&card["item_key"]))
        .filter_map(Value::as_str)
        .collect();
    if requested.is_empty() || requested != measured {
        return Err("requested items differ from measured split review ownership".into());
    }
    for path in membership.keys() {
        if !manifest
            .parts
            .iter()
            .any(|part| part.name.is_none() && part.paths.contains(path))
        {
            return Err("split review manifest omits a measured path".into());
        }
    }
    let mut bindings = BTreeMap::new();
    for key in requested {
        let binding: Binding =
            serde_json::from_slice(&installed(&["part-credit-context", &url, key])?)
                .map_err(|_| "Keeper part binding is malformed")?;
        if binding.key != key || binding.head != manifest.head {
            return Err("Keeper part binding differs from the measured range".into());
        }
        bindings.insert(key.to_owned(), binding);
    }
    Ok(Some(Admission {
        repository,
        membership,
        bindings,
        proof_root,
        url,
    }))
}

/// Publish the full checked pair before enqueueing any Keeper delivery.
pub(crate) fn publish(state: &Path, admission: Admission, group: &mut Value) -> Result<(), String> {
    let manifest: ReviewManifest = serde_json::from_value(group["manifest"].clone())
        .map_err(|_| "invalid part review manifest")?;
    let manifest_digest = manifest.digest();
    if group["manifest_digest"] != manifest_digest || group["verdict"] == "NOREVIEW" {
        return Err("split review did not deliver a bound verdict".into());
    }
    let mut votes = group["seats"]
        .as_array()
        .ok_or("missing active part assignments")?
        .iter()
        .map(|record| vote(state, record, &admission, &manifest, &manifest_digest))
        .collect::<Result<Vec<_>, _>>()?;
    votes.sort_by(|a, b| (&a.family, a.index).cmp(&(&b.family, b.index)));
    let by_family: BTreeMap<_, Vec<_>> =
        votes
            .iter()
            .fold(BTreeMap::<_, Vec<_>>::new(), |mut rows, vote| {
                rows.entry(vote.family.as_str()).or_default().push(vote);
                rows
            });
    if by_family.len() != REQUIRED_SEATS
        || !by_family.values().all(|rows| {
            rows.len() == manifest.parts.len()
                && rows
                    .iter()
                    .enumerate()
                    .all(|(index, vote)| vote.index == index)
        })
    {
        return Err("checked review roster does not cover the complete manifest".into());
    }
    let roster = votes.iter().map(|row| json!({"family":row.family,"index":row.index+1,"run_id":row.run,
        "attempt_id":row.attempt,"record_digest":row.record_digest,"delivery_digest":row.delivery_digest}))
        .collect::<Vec<_>>();
    let membership = json!({"version":1,"repository":admission.repository,"base":manifest.base,
        "head":manifest.head,"manifest_digest":manifest_digest,"paths":admission.membership,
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
    let mut requests = Vec::new();
    for binding in admission.bindings.values() {
        let families = by_family
            .iter()
            .map(|(family, votes)| family_row(family, votes, binding, &admission.membership))
            .collect::<Result<Vec<_>, _>>()?;
        requests.push(json!({"version":1,"key":binding.key,"head":binding.head,"epoch":binding.epoch,
            "round":binding.round,"manifest_digest":manifest_digest,"membership_digest":membership_digest,
            "roster_digest":roster_digest,"families":families}));
    }
    let directory = state.join("review-parts").join(&identity);
    ensure_private_dir(&directory).map_err(|_| "cannot create private review history")?;
    let _lock = lock_for(&directory.join("publish.lock"), Duration::from_secs(2))
        .map_err(|_| "part review history is busy")?;
    let full = serde_json::to_vec(&json!({"version":1,"key":identity,"membership":membership,"roster":roster,
        "manifest":manifest,"checked_results":votes.iter().map(|row| &row.outcome).collect::<Vec<_>>(),
        "requests":requests})).map_err(|_| "cannot encode part review history")?;
    let compact = json!({"version":1,"key":identity,"locator":"full.json","digest":sha256(&full)});
    immutable(&directory.join("full.json"), &full)?;
    immutable(
        &directory.join("compact.json"),
        &serde_json::to_vec(&compact).unwrap(),
    )?;
    group["part_credit_history"] = compact;
    let bytes =
        serde_json::to_vec(&requests).map_err(|_| "cannot encode reconciliation requests")?;
    immutable(&directory.join("requests.json"), &bytes)?;
    let proof = admission
        .proof_root
        .join(format!("{roster_digest}-{membership_digest}.json"));
    immutable(&proof, &bytes)?;
    drop(_lock);
    let bundle = directory
        .to_str()
        .ok_or("part credit directory must be UTF-8")?;
    let _receipts = installed(&["part-credit", &admission.url, bundle])?;
    Ok(())
}

/// Resolve one delivered roster member through the checked terminal reader.
fn vote(
    state: &Path,
    record: &Value,
    admission: &Admission,
    manifest: &ReviewManifest,
    manifest_digest: &str,
) -> Result<Vote, String> {
    let proof = &record[REFERENCE];
    let attempt = proof["attempt"]
        .as_u64()
        .ok_or("missing checked part attempt")?;
    let bytes = crate::result_owner::local_bytes(state, record)?;
    let outcome: Value =
        serde_json::from_slice(&bytes).map_err(|_| "checked result is malformed")?;
    let scope = &outcome["part"];
    let index = scope["index"]
        .as_u64()
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| usize::try_from(index).ok())
        .ok_or("missing delivered part index")?;
    let part = manifest
        .parts
        .get(index)
        .ok_or("delivered part index is outside its manifest")?;
    if outcome["repository"] != admission.repository
        || outcome["head"] != manifest.head
        || outcome["base"] != manifest.base
        || scope["manifest_digest"] != manifest_digest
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
    let findings = unquoted_lines(answer)
        .filter_map(finding)
        .collect::<Result<Vec<_>, _>>()?;
    if findings.iter().any(|finding| {
        !part.paths.contains(&finding.path)
            || !matches!(
                admission.membership.get(&finding.path),
                Some(ReviewPathOwnership::Owned(_))
            )
    }) {
        return Err("split review dissent has no proved item owner".into());
    }
    let dissent = findings.iter().any(|finding| finding.severity != "LOW");
    if dissent != (outcome["verdict"] != "PASS") {
        return Err("split review verdict lacks matching typed findings".into());
    }
    let record_digest = sha256(&bytes);
    let delivery_digest = hash(&json!([
        manifest_digest,
        index + 1,
        part.digest,
        scope["seat_group"],
        run,
        attempt,
        &record_digest
    ]))?;
    Ok(Vote {
        outcome,
        findings,
        family: leg.family.into(),
        index,
        run,
        attempt,
        record_digest,
        delivery_digest,
    })
}

/// Accept only explicit structured findings outside quoted examples.
fn finding(line: &str) -> Option<Result<Finding, String>> {
    let (severity, rest) = line.split_once(char::is_whitespace)?;
    if !matches!(severity, "HIGH" | "MED" | "LOW") {
        return None;
    }
    Some((|| {
        let (location, description) = rest
            .trim()
            .split_once(" - ")
            .ok_or("finding has no explicit location")?;
        let (path, line) = location
            .trim_matches('`')
            .rsplit_once(':')
            .ok_or("finding has no file and line")?;
        let line = line
            .parse::<u64>()
            .ok()
            .filter(|line| *line > 0)
            .ok_or("invalid finding line")?;
        let description = description.trim();
        if !pg_worker_core::review_split::valid_diff_path(path) || description.is_empty() {
            return Err("invalid scoped finding".into());
        }
        Ok(Finding {
            severity: severity.into(),
            path: path.into(),
            line,
            description: description.into(),
        })
    })())
}

/// Reconcile each family using only findings attributed to this item's measured paths.
fn family_row(
    family: &str,
    votes: &[&Vote],
    binding: &Binding,
    membership: &ReviewOwnership,
) -> Result<Value, String> {
    let owned = |path: &str| matches!(membership.get(path), Some(ReviewPathOwnership::Owned(item)) if item == &binding.key);
    let mut contributing: Vec<_> = votes
        .iter()
        .filter(|vote| {
            vote.outcome["part"]["name"].is_string()
                || vote.outcome["part"]["paths"]
                    .as_array()
                    .is_some_and(|paths| paths.iter().any(|path| path.as_str().is_some_and(owned)))
        })
        .collect();
    contributing.sort_by(|a, b| a.run.cmp(&b.run));
    let findings: Vec<_> = contributing
        .iter()
        .flat_map(|vote| &vote.findings)
        .filter(|finding| owned(&finding.path))
        .collect();
    let negative = findings.iter().any(|finding| finding.severity != "LOW");
    if contributing.is_empty()
        || (!negative
            && contributing.iter().any(|vote| {
                vote.outcome["verdict"] != "PASS" && !vote.outcome["part"]["name"].is_string()
            }))
    {
        return Err("part review has incomplete item-specific family coverage".into());
    }
    let source_ids: Vec<_> = contributing.iter().map(|vote| &vote.run).collect();
    let source_proofs: Vec<_> = contributing.iter().map(|vote| json!({"run_id":vote.run,
        "attempt_id":vote.attempt,"record_digest":vote.record_digest,"delivery_digest":vote.delivery_digest})).collect();
    let mut delivery = Vec::new();
    for field in [
        &binding.key,
        &binding.epoch.to_string(),
        &binding.round.to_string(),
        &binding.head,
        &family.to_owned(),
    ] {
        delivery.extend_from_slice(&(field.len() as u64).to_be_bytes());
        delivery.extend_from_slice(field.as_bytes());
    }
    Ok(
        json!({"family":family,"verdict":if negative {"REQUEST_CHANGES"} else {"PASS"},
        "findings_digest":hash(&findings)?,"findings":findings,"delivery_id":sha256(&delivery),
        "source_run_ids":source_ids,"source_proofs":source_proofs}),
    )
}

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

/// Use the installed authenticated outbox boundary after slot and history locks have been released.
fn installed(args: &[&str]) -> Result<Vec<u8>, String> {
    let output = host_command::capture_with_environment(
        Command::new("plangraph").arg("keeper-outbox").args(args),
        Duration::from_secs(60),
    )
    .map_err(|_| "Keeper part outbox unavailable")?;
    if !output.status.success() {
        return Err("Keeper part outbox refused reconciliation".into());
    }
    Ok(output.stdout)
}
