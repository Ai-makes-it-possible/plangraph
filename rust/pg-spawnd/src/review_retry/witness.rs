//! Capture response-side review model identity for one terminal attempt.
use pg_worker_core::{review_run::read_live_log, run::record::RunRecord};
use serde_json::{json, Value};
use std::path::Path;

/// Read the closed log of an admitted attempt rather than reusing its diagnostic tail.
fn admitted_stream(record: &RunRecord) -> Option<String> {
    let path = record.path().with_file_name("live.log");
    if record.get("live_log")?.as_str().map(Path::new) != Some(path.as_path()) {
        return None;
    }
    read_live_log(&path)
        .ok()
        .flatten()
        .filter(|log| log.ends_with('\n'))
}

/// Record a witnessed model on the run and its corresponding attempt.
pub(crate) fn witness(record: &mut RunRecord, leg: &Value, attempt: u32) {
    // Claude's init metadata is response-side evidence. Never infer a witness
    // from the requested model, review prose, or child-writable database.
    if leg["harness"] != "claude" || crate::cli_review::eligible(leg) {
        return;
    }
    let admitted = record
        .get(crate::checked_run_result::REPOSITORY)
        .is_some_and(Value::is_string);
    let stream = if admitted {
        let Some(stream) = admitted_stream(record) else {
            return;
        };
        stream
    } else {
        record
            .get("stdout_tail")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let models: std::collections::BTreeSet<String> = stream
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["type"] == "system" && event["subtype"] == "init")
        .filter_map(|event| {
            event["model"]
                .as_str()
                .filter(|model| !model.trim().is_empty())
                .map(str::to_owned)
        })
        .collect();
    if models.len() != 1 {
        return;
    }
    let model = models.into_iter().next().unwrap();
    record.set("served_model", json!(model));
    record.set("served_family", json!("anthropic"));
    record.set("witness_kind", json!("native_harness"));
    record.set("request_side_model", leg["model"].clone());
    record.set("served_witness_reason", json!("claude system init model"));
    let mut attempts = record.get("attempts").cloned().unwrap_or(json!([]));
    if let Some(row) = attempts
        .as_array_mut()
        .and_then(|a| a.get_mut(attempt as usize - 1))
    {
        for key in [
            "served_model",
            "served_family",
            "witness_kind",
            "request_side_model",
            "served_witness_reason",
        ] {
            row[key] = record.get(key).cloned().unwrap_or(Value::Null);
        }
        record.set("attempts", attempts);
    }
}
