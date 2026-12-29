//! Publish the receipt projection through the live release.
use super::{web_history, web_release::Files};
use crate::throughput::batches::{self, Batch, Stage, Status, UnmatchedRun};
use pg_worker_core::{
    hosts::{names::registry_names, HostRegistry},
    private_words::PrivateWords,
    redact::redact,
    run::{chain_record::commit_id, record::valid_item_key},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::Path,
};

pub(super) const FILE: &str = "batches.json";
pub(super) const MODE: u32 = 0o640;
pub(super) const SETTING: &str = "PLANGRAPH_WEB_BATCHES_OWNER_ONLY";

/// Report an invalid switch while keeping publication off.
pub(super) fn warn_setting(env: &BTreeMap<String, String>) {
    if !matches!(
        env.get(SETTING).map(String::as_str),
        None | Some("on" | "off")
    ) {
        eprintln!("live-page: {SETTING} must be on or off; batch publication is off");
    }
}

/// Apply the current private-file policy and add batch data when it permits publication.
pub(super) fn add(
    out: &Path,
    env: &BTreeMap<String, String>,
    repo: &str,
    files: &mut Files,
) -> std::io::Result<()> {
    let words = private_words(out, env)?;
    if words.is_none() {
        files.remove(crate::settings_page::NAME);
    }
    if let Some(words) = words.filter(|_| enabled(env)) {
        publish(files, env, repo, chrono::Utc::now().timestamp(), &words);
    } else {
        files.remove(FILE);
    }
    Ok(())
}

fn enabled(env: &BTreeMap<String, String>) -> bool {
    env.get(SETTING).is_some_and(|value| value == "on")
}

/// Apply the policy to existing releases and return the readable word list.
pub(super) fn private_words(
    out: &Path,
    env: &BTreeMap<String, String>,
) -> std::io::Result<Option<PrivateWords>> {
    use crate::settings_page::{visit_release_files, withdraw_files, NAME};
    let words = crate::settings_page::words(env);
    if words.is_none() {
        withdraw_files(out, &[FILE, NAME])?;
    } else if enabled(env) {
        let mut fault = None;
        visit_release_files(out, &[FILE], |path| {
            let result = match fs::symlink_metadata(path) {
                Ok(metadata) => check_mode(path, &metadata),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(io::Error::other(format!("{FILE}: {}", error.kind()))),
            };
            if let Err(error) = result {
                fault = Some(error);
            }
            Ok(())
        })?;
        if let Some(error) = fault {
            return Err(error);
        }
    } else {
        withdraw_files(out, &[FILE])?;
    }
    Ok(words)
}

/// Withdraw unsafe evidence and refuse to publish a release on this run.
pub(super) fn check_mode(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.is_file() && metadata.permissions().mode() & 0o7777 == MODE {
        return Ok(());
    }
    fs::remove_file(path).map_err(|error| {
        io::Error::other(format!(
            "{FILE}: unsafe mode or file type, removal failed ({})",
            error.kind()
        ))
    })?;
    Err(io::Error::other(format!(
        "{FILE}: expected a regular file with mode 0640"
    )))
}

/// Publish batches tied to the visible plan and apply the private-word policy.
fn publish(
    files: &mut Files,
    env: &BTreeMap<String, String>,
    repo: &str,
    now: i64,
    words: &PrivateWords,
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
    let state =
        pg_worker_core::spawn_state::resolve_state(None, |key| env.get(key).map(OsString::from));
    let (rows, problems) = match state {
        Ok(state) => {
            let sources = batches::read(&state, &local, &known, now);
            let mut problems: Vec<_> = sources.problems.into_iter().map(str::to_owned).collect();
            problems.extend(unmatched_writers(sources.unmatched, repo, now, words));
            (batches::project(sources.runs, repo, now), problems)
        }
        Err(reason) => (vec![], vec![reason]),
    };
    let reason = (!problems.is_empty()).then(|| problems.join(" "));
    let bytes = data(rows, &plan, &groups, words, now, reason);
    files.insert(FILE.into(), bytes);
}

/// Count recent runs whose source is unverified, including runs without a batch identity.
fn unmatched_writers(
    runs: Vec<UnmatchedRun>,
    repo: &str,
    now: i64,
    words: &PrivateWords,
) -> Option<String> {
    let cutoff = now.saturating_sub(batches::WINDOW);
    let matching = runs
        .into_iter()
        .filter(|run| run.repository.eq_ignore_ascii_case(repo) && run.started >= cutoff);
    let mut count = 0;
    let computers: BTreeSet<_> = matching
        .map(|run| {
            count += 1;
            if run.computer.is_empty() || words.mask(&run.computer) != run.computer {
                "unavailable name".into()
            } else {
                run.computer
            }
        })
        .collect();
    if count == 0 {
        return None;
    }
    let mut shown = String::new();
    let mut remaining = computers.len();
    for name in computers {
        if shown.len() + name.len() + 2 > web_history::PUBLIC_LIMIT / 4 {
            break;
        }
        if !shown.is_empty() {
            shown.push_str(", ");
        }
        shown.push_str(&name);
        remaining -= 1;
    }
    if remaining > 0 {
        shown.push_str(&format!(" and {remaining} more"));
    }
    let noun = if count == 1 { "run" } else { "runs" };
    Some(format!(
        "{count} {noun} with unmatched writer computers: {shown}."
    ))
}

/// Use a stable alias when the receipt identifier would be masked.
fn public_batch_id(words: &PrivateWords, id: &str) -> Option<String> {
    if public_text(words, id).as_deref() == Some(id) {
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
    words: &PrivateWords,
    now: i64,
    reason: Option<String>,
) -> Vec<u8> {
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
            step.reason = step.reason.take().map(|value| {
                public_text(words, &value)
                    .unwrap_or_else(|| "The recorded reason was withheld.".into())
            });
            step.link = step
                .link
                .take()
                .and_then(public_link)
                .or_else(|| step.at.map(|_| batches::DATA_LINK.into()));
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
    if text == batches::DATA_LINK {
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
        "commit" => commit_id(id),
        "pull" | "actions/runs" => {
            id.parse::<u64>().is_ok_and(|number| number > 0)
                && id.bytes().all(|byte| byte.is_ascii_digit())
        }
        _ => false,
    };
    (valid && allows_public_text(words, text)).then(|| text.to_owned())
}

/// Validate the owner file with the same stage order and timestamp bounds as Now.
pub(super) fn valid(data: &Value) -> bool {
    let seconds = |time| (0..=253_402_300_799).contains(&time);
    let Some(generated) = data["generated_at"].as_i64().filter(|&at| seconds(at)) else {
        return false;
    };
    let row_valid = |row: &Value| {
        let Ok(batch) = serde_json::from_value::<Batch>(row.clone()) else {
            return false;
        };
        !batch.id.trim().is_empty()
            && seconds(batch.updated_at)
            && batch.steps[7].state != Status::Missing
            && batch.steps[7].at == Some(generated)
            && batch.steps.iter().zip(Stage::ALL).all(|(step, expected)| {
                step.step == expected
                    && (step.state == Status::Missing || step.at.is_some_and(seconds))
            })
    };
    data["schema"] == 1
        && data
            .get("omitted")
            .is_none_or(|n| n.as_u64().is_some_and(|n| n <= 9_007_199_254_740_991))
        && data["batches"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(row_valid))
}

#[cfg(test)]
#[path = "web_batches_tests.rs"]
mod tests;
