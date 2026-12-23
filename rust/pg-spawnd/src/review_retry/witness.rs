//! Capture response-side review model identity for one terminal attempt.
use pg_worker_core::{
    review_run::read_live_log,
    review_text::{known_identity, successful_claude_result},
    run::record::RunRecord,
};
use serde_json::{json, Value};
use std::path::Path;

/// Read the closed log of an admitted attempt rather than reusing its diagnostic tail.
pub(crate) fn admitted_stream(record: &RunRecord) -> Option<String> {
    let path = record.path().with_file_name("live.log");
    if record.get("live_log")?.as_str().map(Path::new) != Some(path.as_path()) {
        return None;
    }
    let run = path.parent()?;
    crate::evidence::regular(run.parent()?, true).ok()?;
    crate::evidence::regular(run, true).ok()?;
    crate::evidence::regular(&path, false).ok()?;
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
    let mut last_result = None;
    let mut models = std::collections::BTreeSet::new();
    for line in stream.lines().filter(|line| !line.trim().is_empty()) {
        let frame: Value = match serde_json::from_str(line) {
            Ok(frame) => frame,
            Err(_) if admitted => return,
            Err(_) => continue,
        };
        if admitted && frame["type"] == "result" {
            last_result = Some(frame);
        } else if frame["type"] == "system" && frame["subtype"] == "init" {
            if let Some(model) = frame["model"]
                .as_str()
                .filter(|model| !model.trim().is_empty())
            {
                models.insert(model.to_owned());
            }
        }
    }
    if admitted
        && last_result
            .as_ref()
            .and_then(successful_claude_result)
            .is_none()
    {
        return;
    }
    if models.len() != 1 {
        return;
    }
    let model = models.into_iter().next().unwrap();
    if !known_identity(&model) {
        return;
    }
    let mut attempts = record.get("attempts").cloned().unwrap_or(json!([]));
    let Some(row) = attempt
        .checked_sub(1)
        .and_then(|index| attempts.as_array_mut()?.get_mut(index as usize))
        .filter(|row| row.is_object())
    else {
        return;
    };
    if last_result.is_some() {
        record.set("finish_reason", json!("stop"));
    }
    record.set("served_model", json!(model));
    record.set("served_family", json!("anthropic"));
    record.set("witness_kind", json!("native_harness"));
    record.set("request_side_model", leg["model"].clone());
    record.set("served_witness_reason", json!("claude system init model"));
    for key in [
        "served_model",
        "served_family",
        "witness_kind",
        "request_side_model",
        "served_witness_reason",
        "finish_reason",
    ] {
        row[key] = record.get(key).cloned().unwrap_or(Value::Null);
    }
    record.set("attempts", attempts);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A native Claude witness needs a closed successful result, not the diagnostic tail.
    #[test]
    fn checked_witness_requires_closed_terminal_frame() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join("runs/run-review");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("live.log");
        let init = json!({"type":"system","subtype":"init","model":"claude-fixture"});
        let result =
            json!({"type":"result","subtype":"success","is_error":false,"result":"VERDICT: PASS"});
        let seed = json!({"run_id":"run-review","role":"review","status":"completed",
            "checked_review_repository":"demo","live_log":path,"stdout_tail":format!("{init}\n{result}"),
            "attempts":[{"status":"completed"}]});
        std::fs::write(dir.join("record.json"), seed.to_string()).unwrap();
        let leg = json!({"harness":"claude","id":"fixture","model":"claude-fixture"});
        for invalid in [
            format!("{init}\n{result}"),
            format!("{init}\n"),
            format!(
                "{init}\n{result}\n{}\n",
                json!({"type":"result","is_error":true,"result":"partial"})
            ),
            format!("{init}\n{}\n", json!({"type":"result","is_error":false})),
            format!(
                "{init}\n{}\n",
                json!({"type":"result","is_error":false,"subtype":"error_max_turns","result":"partial"})
            ),
            format!("{result}\n"),
            format!("{init}\n{result}\n{{corrupt\n"),
            format!("{init}\n{{corrupt\n{result}\n"),
            format!(
                "{init}\n{}\n{result}\n",
                json!({"type":"system","subtype":"init","model":"unknown"})
            ),
            format!(
                "{}\n{result}\n",
                json!({"type":"system","subtype":"init","model":" Null "})
            ),
            format!(
                "{init}\n{}\n{result}\n",
                json!({"type":"system","subtype":"init","model":"other-fixture"})
            ),
        ] {
            std::fs::write(&path, invalid).unwrap();
            let mut record = RunRecord::read(state.path(), "run-review").unwrap();
            witness(&mut record, &leg, 1);
            assert!(record.get("witness_kind").is_none());
            assert!(record.get("finish_reason").is_none());
            assert!(record.get("attempts").unwrap()[0]["finish_reason"].is_null());
        }
        let mut record = RunRecord::read(state.path(), "run-review").unwrap();
        std::fs::write(path, format!("{init}\n{result}\n")).unwrap();
        let mut malformed_attempt = RunRecord::read(state.path(), "run-review").unwrap();
        malformed_attempt.set("attempts", json!([false]));
        witness(&mut malformed_attempt, &leg, 1);
        assert!(malformed_attempt.get("witness_kind").is_none());
        assert_eq!(malformed_attempt.get("attempts"), Some(&json!([false])));
        witness(&mut record, &leg, 1);
        assert_eq!(record.get("finish_reason"), Some(&json!("stop")));
        assert_eq!(
            record.get("attempts").unwrap()[0]["witness_kind"],
            "native_harness"
        );
        assert_eq!(record.get("attempts").unwrap()[0]["finish_reason"], "stop");
    }
}
