//! Verify writer scope on the built-in adapter's Keeper connection.
use crate::{lane_claim::leased, lane_keeper::scope_claim};
use pg_worker_core::run::record::valid_run_id;
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    time::{Duration, Instant},
};

pub const VERB: &str = "verify-writer-scope";
const INPUT_CHARS: usize = 131_073;
const INPUT_ERROR: &str = "scope verification needs the writer parent and item keys";

/// Keep the legacy admission decision for native callers.
pub fn verify_legacy(parent: &str, items: &[String]) -> Result<(), String> {
    verify(parent, items.iter().map(String::as_str), false).map(|_| ())
}

fn verify<'a>(
    parent: &str,
    items: impl IntoIterator<Item = &'a str>,
    evidence: bool,
) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut grants = Vec::new();
    for key in items {
        let row = scope_claim(key, deadline)?;
        if row["state"] != "claimed" || row["claimed_by"] != parent {
            return Err(format!("{key} is not claimed by the native writer parent"));
        }
        if evidence {
            grants.push(grant(key, parent, &row)?);
        }
    }
    Ok(if evidence {
        json!({"ok":true,"evidence_version":1,"grants":grants})
    } else {
        json!({"ok":true})
    })
}

fn grant(key: &str, parent: &str, row: &Value) -> Result<Value, String> {
    let epoch = row["epoch"].as_u64().unwrap_or_default();
    let error = || format!("{key} has no verified current claim binding");
    if row["key"] != key
        || epoch == 0
        || row["claim_binding_epoch"].as_u64() != Some(epoch)
        || !leased(row)
    {
        return Err(error());
    }
    let binding = match row.get("claim_run_id") {
        Some(run) => {
            let run_id = run
                .as_str()
                .filter(|id| valid_run_id(id))
                .ok_or_else(error)?;
            json!({"kind":"bound","run_id":run_id})
        }
        None => json!({"kind":"unbound"}),
    };
    Ok(json!({"key":key,"claimed_by":parent,"epoch":epoch,"binding":binding}))
}

fn request(input: impl Read) -> Result<Value, String> {
    let mut text = String::new();
    input
        .take((4 * INPUT_CHARS) as u64)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if let Some((end, _)) = text.char_indices().nth(INPUT_CHARS) {
        text.truncate(end);
    }
    let request: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let parent = request["parent"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or(INPUT_ERROR)?;
    let items = request["items"]
        .as_array()
        .filter(|items| (1..=50).contains(&items.len()))
        .ok_or(INPUT_ERROR)?;
    let items = items
        .iter()
        .map(|item| {
            item.as_str()
                .filter(|key| !key.is_empty())
                .ok_or(INPUT_ERROR)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let evidence = match request.get("evidence_version") {
        None => false,
        Some(version) if version.as_u64() == Some(1) => true,
        Some(_) => return Err("unsupported scope evidence version".into()),
    };
    verify(parent, items, evidence)
}

/// Serve the legacy stdin/stdout protocol, with explicit opt-in for claim evidence.
pub fn run(input: impl Read, mut output: impl Write, mut errors: impl Write) -> i32 {
    match request(input).and_then(|reply| writeln!(output, "{reply}").map_err(|e| e.to_string())) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(errors, "{error}");
            2
        }
    }
}
