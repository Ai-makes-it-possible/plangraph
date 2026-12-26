//! Publish the receipt projection through the live release and report its first failure.
use super::{web_history, web_release::Files};
use crate::throughput::batches::{self, Batch, Stage};
use pg_worker_core::{
    lane_delete::valid_sha, private_words::PrivateWords, redact::redact,
    run::record::valid_item_key,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
};

pub(super) const FILE: &str = "batches.json";

/// Publish from the plan and fleet labels used by Now, and apply the mask before reporting faults.
pub(super) fn publish(
    files: &mut Files,
    env: &BTreeMap<String, String>,
    repo: &str,
    now: i64,
    alarm: impl FnMut(&str, &str, &str),
) {
    let json_file = |name: &str| {
        files
            .get(name)
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or_default()
    };
    let plan = json_file("plan.json");
    let groups = json_file("groups.json");
    let agents = json_file("agents.json");
    let local = ["PLANGRAPH_HOST", "PLANGRAPH_HOST_NAME", "HOST_LINK_ID"]
        .into_iter()
        .find_map(|key| env.get(key).filter(|value| !value.is_empty()).cloned())
        .unwrap_or_else(pg_worker_core::cargo_pool::host_name);
    let state =
        pg_worker_core::spawn_state::resolve_state(None, |key| env.get(key).map(OsString::from))
            .and_then(|state| {
                batches::read(&state, &local).map_err(|_| "Batch records could not be read.".into())
            });
    let (rows, reason) = match state {
        Ok(runs) => (batches::project(runs, now), None),
        Err(reason) => (vec![], Some(reason)),
    };
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|row| row.repository == repo)
        .collect();
    let words = crate::settings_page::words(env);
    if let Some(words) = words.as_ref() {
        report(&rows, &plan, words, alarm);
    }
    let bytes = data(rows, &plan, &groups, &agents, words.as_ref(), now, reason);
    files.insert(FILE.into(), bytes);
}

/// Deliver only the first fault to the lane owner, using the same identifier as the public batch.
pub(super) fn report(
    rows: &[Batch],
    plan: &Value,
    words: &PrivateWords,
    mut alarm: impl FnMut(&str, &str, &str),
) {
    for batch in rows {
        let Some(step) = batch.first_broken() else {
            continue;
        };
        let (lane, stage) = match step.step {
            Stage::Pick => ("H1", "pick"),
            Stage::Admission => ("B1", "place and claim"),
            Stage::Write => ("B4", "write and check"),
            Stage::Review => ("B3", "review"),
            Stage::Land => ("B4", "land"),
            _ => continue,
        };
        let prefix = format!("plangraph:ONE-PIPELINE-{lane}-");
        let mut owners = plan["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["key"].as_str())
            .filter(|key| {
                key.starts_with(&prefix)
                    && valid_item_key(key)
                    && !key
                        .rsplit_once("-REGRESSION-")
                        .is_some_and(|(_, number)| number.parse::<u64>().is_ok())
            });
        let Some(owner) = owners.next().filter(|_| owners.next().is_none()) else {
            eprintln!("live-page: no unique incident item for pipeline stage {stage}");
            continue;
        };
        let Some(batch_id) = public_batch_id(words, &batch.id) else {
            continue;
        };
        let id = format!("pipeline-batch:{batch_id}");
        let message = format!("pipeline-plan: batch {batch_id} broke at {stage}.");
        if [id.as_str(), owner, message.as_str()]
            .into_iter()
            .all(|text| allows_public_text(words, text))
        {
            alarm(&id, owner, &message);
        }
    }
}

/// Use a stable alias when the receipt identifier would be masked.
fn public_batch_id(words: &PrivateWords, id: &str) -> Option<String> {
    if words.mask(id) == id {
        return Some(id.into());
    }
    let alias = format!("batch-{:x}", Sha256::digest(id.as_bytes()));
    allows_public_text(words, &alias).then_some(alias)
}

/// Check configured private words in text built from public keys or verified references.
/// The generic redactor also masks commit SHAs and the publisher's own batch aliases.
fn allows_public_text(words: &PrivateWords, text: &str) -> bool {
    words.mask(text) == redact(text)
}

/// Retain only public items and known computer labels, with the current private-word policy.
fn data(
    mut rows: Vec<Batch>,
    plan: &Value,
    groups: &Value,
    agents: &Value,
    words: Option<&PrivateWords>,
    now: i64,
    reason: Option<String>,
) -> Vec<u8> {
    let Some(words) = words else {
        return json!({"schema":1,"generated_at":now,"batches":[],
            "reason":"Batch records are held back until the private-word list is available."})
        .to_string()
        .into_bytes();
    };
    let hidden: BTreeSet<_> = groups["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["hidden"] == true)
        .filter_map(|row| row["project"].as_str())
        .collect();
    let keys: BTreeSet<_> = plan["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| {
            row["project"]
                .as_str()
                .is_some_and(|name| !hidden.contains(name))
        })
        .filter_map(|row| row["key"].as_str())
        .filter(|key| allows_public_text(words, key))
        .collect();
    let computers: BTreeSet<_> = web_history::hosts(agents)
        .map(|(_, name, _)| name)
        .collect();
    rows.retain_mut(|batch| {
        if words.mask(&batch.repository) != batch.repository
            || !batch.items.iter().all(|item| keys.contains(item.as_str()))
        {
            return false;
        }
        let Some(id) = public_batch_id(words, &batch.id) else {
            return false;
        };
        batch.id = id;
        if !computers.contains(batch.computer.as_str())
            || words.mask(&batch.computer) != batch.computer
        {
            batch.computer.clear();
        }
        let public_link = |link: String| proof_link(words, &batch.repository, &keys, &link);
        for step in &mut batch.steps {
            step.reason = step
                .reason
                .take()
                .and_then(|value| public_text(words, &value));
            step.link = step
                .link
                .take()
                .and_then(public_link)
                .or_else(|| step.at.map(|_| format!("./{FILE}")));
            step.incident = step.incident.take().and_then(public_link);
            step.proofs.retain_mut(|proof| {
                let Some(line) = public_text(words, &proof.line) else {
                    return false;
                };
                proof.line = line;
                proof.link = proof.link.take().and_then(public_link);
                true
            });
        }
        true
    });
    web_history::bounded(
        &json!({"schema":1,"generated_at":now,"batches":rows,"reason":reason}),
        || json!({"schema":1,"generated_at":now,"batches":[],"reason":"Batch records exceed the publication limit."}),
    )
}

/// Hold back diagnostics with control characters or local filesystem paths.
fn public_text(words: &PrivateWords, text: &str) -> Option<String> {
    if text.len() > 1024
        || text.chars().any(char::is_control)
        || text.split_whitespace().any(|part| {
            let part = part.trim_start_matches(['(', '[', '"', '\'', '`']);
            part.starts_with('/')
                || part.starts_with("~/")
                || part.contains(":\\")
                || part.contains("file://")
        })
    {
        return None;
    }
    Some(words.mask(text))
}

/// Keep policy-safe links to the snapshot, visible items or this repository's GitHub evidence.
fn proof_link(
    words: &PrivateWords,
    repo: &str,
    keys: &BTreeSet<&str>,
    text: &str,
) -> Option<String> {
    if text == format!("./{FILE}") {
        return Some(text.into());
    }
    if keys.contains(text) && valid_item_key(text) {
        let link = format!("#sel={text}");
        return allows_public_text(words, &link).then_some(link);
    }
    let tail = text
        .strip_prefix("https://github.com/")?
        .strip_prefix(repo)?
        .strip_prefix('/')?;
    let (kind, id) = tail.rsplit_once('/')?;
    let valid = match kind {
        "commit" => valid_sha(id),
        "pull" | "actions/runs" => {
            id.parse::<u64>().is_ok_and(|number| number > 0)
                && id.bytes().all(|byte| byte.is_ascii_digit())
        }
        _ => false,
    };
    (valid && allows_public_text(words, text)).then(|| text.to_owned())
}

#[cfg(test)]
#[path = "web_batches_tests.rs"]
mod tests;
