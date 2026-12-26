//! Publish the receipt projection through the live release and report its first failure.
use super::{web_history, web_release::Files};
use crate::throughput::batches::{self, Batch, Stage, UnmatchedRun};
use pg_worker_core::{
    hosts::{names::registry_names, HostRegistry},
    lane_delete::valid_sha,
    private_words::PrivateWords,
    redact::redact,
    run::record::valid_item_key,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::Path,
};

pub(super) const FILE: &str = "batches.json";

/// Publish batches tied to the visible plan and apply the mask before reporting faults.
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
    let registry = ["HOME", "XDG_CONFIG_HOME"]
        .into_iter()
        .find_map(|key| env.get(key).filter(|value| !value.is_empty()))
        .and_then(|home| {
            HostRegistry::load(
                &crate::paths::config_from_env(Path::new(home), env).join("hosts.json"),
            )
            .ok()
        });
    let local = registry
        .as_ref()
        .map(|hosts| hosts.self_host().id.clone())
        .unwrap_or_else(|| {
            ["PLANGRAPH_HOST", "PLANGRAPH_HOST_NAME", "HOST_LINK_ID"]
                .into_iter()
                .find_map(|key| env.get(key).filter(|value| !value.is_empty()).cloned())
                .unwrap_or_else(pg_worker_core::cargo_pool::host_name)
        });
    let known = registry.as_ref().map(registry_names).unwrap_or_default();
    let words = crate::settings_page::words(env);
    let state =
        pg_worker_core::spawn_state::resolve_state(None, |key| env.get(key).map(OsString::from));
    let (rows, mut problems) = match state {
        Ok(state) => {
            let sources = batches::read(&state, &local, &known);
            let mut problems: Vec<_> = sources.problems.into_iter().map(str::to_owned).collect();
            if let Some(words) = words.as_ref() {
                problems.extend(unmatched_writers(sources.unmatched, repo, now, words));
            }
            (batches::project(sources.runs, now), problems)
        }
        Err(reason) => (vec![], vec![reason]),
    };
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|row| row.repository == repo)
        .collect();
    if let Some(words) = words.as_ref() {
        report(&rows, &plan, words, alarm);
    } else {
        problems
            .push("Batch records are held back until the private-word list is available.".into());
    }
    let reason = (!problems.is_empty()).then(|| problems.join(" "));
    let bytes = data(rows, &plan, &groups, words.as_ref(), now, reason);
    files.insert(FILE.into(), bytes);
}

/// Count recent runs whose source is unverified, including runs without a batch identity.
fn unmatched_writers(
    runs: Vec<UnmatchedRun>,
    repo: &str,
    now: i64,
    words: &PrivateWords,
) -> Option<String> {
    let mut count = 0;
    let mut computers = BTreeSet::new();
    for run in runs {
        if run.repository != repo
            || !(now.saturating_sub(batches::WINDOW)..=now).contains(&run.started)
        {
            continue;
        }
        count += 1;
        computers.insert(
            if !run.computer.is_empty() && words.mask(&run.computer) == run.computer {
                run.computer
            } else {
                "unavailable name".into()
            },
        );
    }
    if count == 0 {
        return None;
    }
    let mut names_bytes = 0;
    let shown: Vec<_> = computers
        .iter()
        .take_while(|name| {
            names_bytes += name.len() + 2;
            names_bytes <= web_history::PUBLIC_LIMIT / 4
        })
        .map(String::as_str)
        .collect();
    let more = computers.len() - shown.len();
    let suffix = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    let noun = if count == 1 { "run" } else { "runs" };
    Some(format!(
        "{count} {noun} with unmatched writer computers: {}{suffix}.",
        shown.join(", ")
    ))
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

/// Retain visible items and mask computer labels and evidence with the current private-word policy.
fn data(
    mut rows: Vec<Batch>,
    plan: &Value,
    groups: &Value,
    words: Option<&PrivateWords>,
    now: i64,
    reason: Option<String>,
) -> Vec<u8> {
    let Some(words) = words else {
        return json!({"schema":1,"generated_at":now,"batches":[],"reason":reason})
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
        if words.mask(&batch.computer) != batch.computer {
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
    bounded(rows, now, reason)
}

/// Keep the longest leading prefix that fits, accounting for JSON commas and the omission count.
fn bounded(rows: Vec<Batch>, now: i64, reason: Option<String>) -> Vec<u8> {
    let mut file = json!({"schema":1,"generated_at":now,"batches":[],"reason":reason,"omitted":0});
    let envelope_bytes = file.to_string().len() - 1; // The zero placeholder is replaced below.
    let total = rows.len();
    let mut retained = Vec::new();
    let mut row_bytes = 0;
    for row in rows {
        let row = json!(row);
        let next_bytes = row_bytes + usize::from(!retained.is_empty()) + row.to_string().len();
        let omitted = total - retained.len() - 1;
        if envelope_bytes + next_bytes + omitted.to_string().len() > web_history::PUBLIC_LIMIT {
            break;
        }
        retained.push(row);
        row_bytes = next_bytes;
    }
    file["omitted"] = json!(total - retained.len());
    file["batches"] = Value::Array(retained);
    file.to_string().into_bytes()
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
