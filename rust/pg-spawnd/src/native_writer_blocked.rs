//! Structured no-diff replies from a writer's bound status artifact.
use super::Driver;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, io::Read, path::Path, time::SystemTime};

/// Tell feeder writers how to report an authoritative input block under this run identity.
pub(super) fn prompt<'a>(record: &Value, base: &str, text: &'a str) -> std::borrow::Cow<'a, str> {
    let lane = record["push_ref"].as_str().unwrap_or_default();
    let (Some(id), Some(status)) = (
        record["run_id"].as_str(),
        record["writer_status_path"].as_str(),
    ) else {
        return text.into();
    };
    if !lane.starts_with("refs/heads/lane/feeder-") {
        return text.into();
    }
    format!(
        "{text}\n\nIf authoritative Keeper input is missing and HEAD is still {base} with a clean source tree, write one JSON object to {status} and end the turn. Use schema_version 1, result BLOCKED, run_id {id}, base_sha and head_sha {base}, and items containing item_key, owner and input_id for each proven block."
    )
    .into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    schema_version: u32,
    result: String,
    run_id: String,
    base_sha: String,
    head_sha: String,
    items: Vec<Input>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Input {
    item_key: String,
    owner: String,
    input_id: String,
}

/// Trust only a newly written reply for the current run, session, and clean admitted head.
pub(super) fn reply(
    driver: &mut impl Driver,
    record: &Value,
    session: &str,
    base: &str,
    head: &str,
) -> Option<Vec<Input>> {
    if session.is_empty()
        || record["session_id"] != session
        || base != head
        || record["admitted_base_sha"]
            .as_str()
            .is_some_and(|admitted| admitted != base)
    {
        return None;
    }
    let turn = record["writer_turns"].as_array()?.last()?;
    let timestamp = |text: &Value| {
        chrono::DateTime::parse_from_rfc3339(text.as_str()?)
            .ok()
            .map(SystemTime::from)
    };
    let started = timestamp(&turn["started"])?;
    let ended = timestamp(&turn["ended"])?;
    let artifact = Path::new(record["writer_status_path"].as_str()?);
    let root = driver.blocked_artifact_root(record)?;
    if artifact.parent()? != root || root.canonicalize().ok()? != root {
        return None;
    }
    let file = pg_spawnd::record_file::open_record(artifact).ok()?;
    let modified = file.metadata().ok()?.modified().ok()?;
    if !(started..=ended).contains(&modified) {
        return None;
    }
    const MAX_BYTES: u64 = 16 * 1024;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let reply: Reply = serde_json::from_slice(&bytes).ok()?;
    if reply.schema_version != 1
        || reply.result != "BLOCKED"
        || record["run_id"] != reply.run_id
        || reply.base_sha != base
        || reply.head_sha != head
        || reply.items.is_empty()
        || !pg_worker_core::run::record::valid_run_id(&reply.run_id)
    {
        return None;
    }
    let roster = pg_spawnd::lane_guard::record_keys(record);
    let mut seen = BTreeSet::new();
    for input in &reply.items {
        if !roster.contains(&input.item_key)
            || !seen.insert(&input.item_key)
            || !identifier(&input.input_id)
            || !identifier(&input.owner)
        {
            return None;
        }
    }
    (driver.clean_source(record).ok()? && driver.head().ok()? == head).then_some(reply.items)
}

/// Inspect the index, tracked files and untracked source through the actual Git checkout.
pub(super) fn clean_source(record: &Value) -> Result<bool, String> {
    let cwd = record["cwd"]
        .as_str()
        .ok_or("blocked writer has no checkout")?;
    let mut command = std::process::Command::new("git");
    command.current_dir(cwd).args([
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--untracked-files=all",
    ]);
    pg_worker_core::host_command::output(&mut command, std::time::Duration::from_secs(5))
        .map(|status| status.is_empty())
        .map_err(|error| error.to_string())
}

/// Reject empty, unbounded or multiline identifiers.
fn identifier(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
}
