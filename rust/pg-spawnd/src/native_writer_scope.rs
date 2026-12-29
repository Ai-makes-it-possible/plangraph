//! Authorize and retain typed additions to a native writer's admitted items.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(crate) struct Admission {
    pub decision: String,
    pub add_items: Vec<String>,
    #[serde(default)]
    pub parent_epochs: BTreeMap<String, (u64, bool)>,
}

/// Refuse invalid keys before asking Keeper to check who holds them.
fn request_keys(items: &[String]) -> Result<Vec<String>, String> {
    if items.len() > pg_spawnd::lane_guard::MAX_KEYS {
        return Err("too many scope addition keys".into());
    }
    let mut keys = BTreeSet::new();
    for item in items {
        let parsed = pg_spawnd::lane_guard::item_keys(&format!("Plan item: {item}"));
        if item.chars().any(char::is_whitespace)
            || parsed.as_slice() != [pg_spawnd::lane_guard::normalize(item)]
        {
            return Err("scope addition requires complete plan-item keys".into());
        }
        keys.extend(parsed);
    }
    Ok(keys.into_iter().collect())
}

/// Bind the requested change to the launch principal and the verified Keeper claims.
fn admit_with(
    record: &Value,
    items: &[String],
    decision: Option<&str>,
    verify: impl FnOnce(&str, &[String]) -> Result<BTreeMap<String, (u64, bool)>, String>,
) -> Result<Option<Admission>, String> {
    if items.is_empty() && decision.is_none() {
        return Ok(None);
    }
    let decision = decision
        .filter(|id| {
            id.strip_prefix("D-")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .ok_or("scope addition requires a routing decision D-id")?;
    let keys = request_keys(items)?;
    if keys.is_empty() {
        return Err("scope addition requires at least one item".into());
    }
    let mut combined = admitted_keys(record);
    combined.extend(
        record["item_keys"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item.as_str().map(str::to_owned)),
    );
    combined.extend(keys.iter().cloned());
    if combined.len() > pg_spawnd::lane_guard::MAX_KEYS {
        return Err("scope addition exceeds the native writer item limit".into());
    }
    let parent = record["keeper_parent_principal"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or("native writer has no authenticated Keeper parent for a scope addition")?;
    let parent_epochs = verify(parent, &keys)?;
    Ok(Some(Admission {
        decision: decision.into(),
        add_items: keys,
        parent_epochs,
    }))
}

/// Pin the local launch parent's identity while the caller's ancestry can still be checked.
#[cfg(target_os = "linux")]
pub(crate) fn bind_launch_parent(state: &Path, record: &mut Value) {
    use pg_worker_core::run::{group_unix, record::run_dir};
    let caller = || {
        let run = std::env::var(pg_worker_core::writer_publish::WRITER_RUN_ID).ok()?;
        let path = run_dir(state, &run).ok()?.join("record.json");
        let parent = pg_spawnd::record_file::read_json(&path).ok()?;
        let pid = u32::try_from(parent["supervisor_pid"].as_u64()?).ok()?;
        let proc_root = Path::new("/proc");
        let parent_pid = |pid: &u32| group_unix::proc_parent(proc_root, *pid);
        let ancestors = std::iter::successors(Some(std::process::id()), parent_pid);
        let start = group_unix::proc_start_time(proc_root, pid)?;
        (parent["run_id"] == run
            && parent["keeper_parent_principal"] == record["keeper_parent_principal"]
            && parent["supervisor_pid_start"] == start
            && ancestors.skip(1).take(64).any(|ancestor| ancestor == pid))
        .then_some(run)
    };
    record["keeper_parent_run_id"] = json!(caller());
}

/// Verify additions against Keeper before queueing them.
pub(crate) fn admit(
    record: &Value,
    items: &[String],
    decision: Option<&str>,
) -> Result<Option<Admission>, String> {
    let parent_run = record["keeper_parent_run_id"].as_str();
    admit_with(record, items, decision, |parent, keys| {
        let deadline = Instant::now() + Duration::from_secs(30);
        let tools = std::env::var_os("PATH").unwrap_or_default();
        keys.iter()
            .map(|key| {
                parent_epoch(key, parent, parent_run, &tools, deadline)
                    .map(|grant| (key.clone(), grant))
            })
            .collect()
    })
}

/// Read the epoch and binding kind of a live claim held by the launch parent.
fn parent_epoch(
    key: &str,
    parent: &str,
    run: Option<&str>,
    tools: &std::ffi::OsStr,
    deadline: Instant,
) -> Result<(u64, bool), String> {
    let item = pg_spawnd::lane_keeper::live_claim(key, tools, Some(deadline))?;
    if item["key"] == key
        && pg_spawnd::lane_claim::parent_holds(&item, parent, run)
            .map_err(|error| format!("{key}: {error}"))?
    {
        if let Some(epoch) = item["epoch"].as_u64().filter(|epoch| *epoch > 0) {
            return Ok((epoch, item.get("claim_run_id").is_some()));
        }
    }
    Err(format!(
        "{key} has no live epoch held by the native writer parent"
    ))
}

/// Check the saved parent grants for typed scope additions before Git writes.
pub(super) fn confirm_publication(path: &Path, tools: &str) -> Result<(), String> {
    let mut record =
        pg_spawnd::record_file::read_json(path).map_err(|error| format!("{error:?}"))?;
    let directory = path.parent().ok_or("writer record directory missing")?;
    crate::native_steer::project_admissions(directory, &mut record)?;
    let keys = admitted_keys(&record);
    if keys.is_empty() {
        return Ok(());
    }
    let grants: Vec<Admission> = serde_json::from_value(record["scope_admissions"].clone())
        .map_err(|_| "saved writer scope grants are invalid")?;
    let epochs: BTreeMap<_, _> = grants
        .into_iter()
        .flat_map(|grant| grant.parent_epochs)
        .collect();
    let parent = record["keeper_parent_principal"]
        .as_str()
        .ok_or("writer scope has no parent")?;
    let run = record["keeper_parent_run_id"].as_str();
    let deadline = Instant::now() + Duration::from_secs(30);
    for key in keys {
        let saved = epochs.get(&key).ok_or_else(|| {
            format!("{key} has no saved parent lease epoch; add it again with typed steer")
        })?;
        if parent_epoch(&key, parent, run, tools.as_ref(), deadline)? != *saved {
            return Err(format!(
                "{key} parent lease differs from the saved scope grant"
            ));
        }
    }
    Ok(())
}

/// Project an idempotent scope grant into the native record and its active item membership.
pub(crate) fn record_admission(record: &mut Value, admission: &Admission) {
    if !record["scope_admissions"].is_array() {
        record["scope_admissions"] = json!([]);
    }
    let evidence = record["scope_admissions"].as_array_mut().unwrap();
    let admission_row = json!(admission);
    if !evidence.contains(&admission_row) {
        evidence.push(admission_row);
    }
    if !record["item_keys"].is_array() {
        record["item_keys"] = json!(record["item_key"].as_str().into_iter().collect::<Vec<_>>());
    }
    let keys = record["item_keys"].as_array_mut().unwrap();
    for key in &admission.add_items {
        if !keys.iter().any(|seen| seen == key.as_str()) {
            keys.push(json!(key));
        }
    }
}

/// Read the committed trailer allowlist additions from the recorded steering grants.
pub(crate) fn admitted_keys(record: &Value) -> BTreeSet<String> {
    record["scope_admissions"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|row| row["add_items"].as_array().into_iter().flatten())
        .filter_map(|key| key.as_str().map(str::to_owned))
        .collect()
}

/// Read one bounded snapshot of the saved launch request.
fn request_bytes(path: &Path) -> Result<Vec<u8>, String> {
    use pg_spawnd::record_file::{open_record, MAX_RECORD_BYTES};
    let mut bytes = Vec::new();
    open_record(path)
        .and_then(|file| file.take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("native request unreadable: {error}"))?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err("native request exceeds the record size limit".into());
    }
    Ok(bytes)
}

/// Parse and pin the same launch snapshot before exposing the brief to the writer.
pub(crate) fn read_request(path: &Path) -> Result<(Value, String), String> {
    let bytes = request_bytes(path)?;
    let record = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid native request: {error}"))?;
    Ok((record, format!("{:x}", Sha256::digest(&bytes))))
}

const REQUEST_CHANGED: &str =
    "native-request.json changed; use typed steer with add_items to extend the writer brief";

/// Verify the current bytes against the launch digest before using any request fields.
fn verified_bytes(record: &Value, path: &Path) -> Result<Vec<u8>, String> {
    let snapshot = request_bytes(path);
    if record.get("native_request_sha256").is_some_and(|digest| {
        !digest.is_null()
            && !digest.as_str().is_some_and(|expected| {
                snapshot
                    .as_ref()
                    .is_ok_and(|bytes| format!("{:x}", Sha256::digest(bytes)) == expected)
            })
    }) {
        return Err(REQUEST_CHANGED.into());
    }
    snapshot
}

/// Reopen the exact checked bytes for a saved writer run.
pub(crate) fn read_verified_request(record: &Value, path: &Path) -> Result<Value, String> {
    let bytes = verified_bytes(record, path)?;
    serde_json::from_slice(&bytes).map_err(|error| format!("invalid native request: {error}"))
}

/// Use the same launch roster and approved additions for the commit hook and the head gate.
/// Older requests without lane admission retain their statement-based assignments.
pub(crate) fn trailer_keys(path: &Path, legacy_brief: &str) -> Result<Vec<String>, String> {
    let legacy = || pg_spawnd::lane_guard::item_keys(legacy_brief);
    if !path.try_exists().map_err(|error| error.to_string())? {
        return Ok(legacy());
    }
    let mut writer = crate::records::read_record_file(path)
        .map_err(|error| error.into_error_data().message.into_owned())?;
    let directory = path.parent().ok_or("writer record directory missing")?;
    let lane_admitted = writer["lane_admitted"] == true;
    let mut keys = if lane_admitted || !writer["native_request_sha256"].is_null() {
        let request = read_verified_request(&writer, &directory.join("native-request.json"))?;
        let card = &request["card"];
        if card["lane_admitted"] == true {
            let keys = pg_worker_core::writer_batch_input::card_keys(
                &json!({"item_keys":card["item_keys"]}),
                None,
            )?;
            if keys.is_empty() {
                return Err("native request has an empty admitted writer roster".into());
            }
            keys
        } else if lane_admitted {
            return Err("native request has no admitted writer roster".into());
        } else {
            legacy()
        }
    } else {
        legacy()
    };
    crate::native_steer::project_admissions(directory, &mut writer)?;
    keys.extend(admitted_keys(&writer));
    keys.sort_unstable();
    keys.dedup();
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_admits_only_claims_verified_for_the_launch_parent() {
        let record = json!({"keeper_parent_principal":"fixture-parent"});
        let claim = "demo:CLAIMED".to_string();
        let verify = |parent: &str, keys: &[String]| {
            assert_eq!(parent, "fixture-parent");
            if keys == [claim.as_str()] {
                Ok(BTreeMap::from([(claim.clone(), (7, false))]))
            } else {
                Err("item is not claimed by the parent".into())
            }
        };
        let grant = admit_with(&record, std::slice::from_ref(&claim), Some("D-1"), verify)
            .unwrap()
            .unwrap();
        let mut record = record;
        record_admission(&mut record, &grant);
        record_admission(&mut record, &grant);
        assert_eq!(admitted_keys(&record), BTreeSet::from([claim]));
        assert_eq!(record["scope_admissions"].as_array().unwrap().len(), 1);
        assert_eq!(record["scope_admissions"][0]["decision"], "D-1");
        let denied = admit_with(&record, &["demo:UNCLAIMED".into()], Some("D-1"), |_, _| {
            Err("not claimed".into())
        });
        assert_eq!(denied.err().as_deref(), Some("not claimed"));
    }

    #[test]
    fn a_saved_request_edit_names_the_typed_steer_instead() {
        let fixture = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(fixture.path(), "{}\n").unwrap();
        let record = json!({"native_request_sha256":read_request(fixture.path()).unwrap().1});
        assert!(read_verified_request(&record, fixture.path()).is_ok());
        std::fs::write(fixture.path(), "{\"prompt\":\"changed\"}\n").unwrap();
        assert!(read_verified_request(&record, fixture.path())
            .unwrap_err()
            .contains("typed steer"));
    }
}
