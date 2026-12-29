//! Capture response-side review model identity for one terminal attempt.
use pg_worker_core::{
    review_run::read_live_log,
    review_text::{known_identity, successful_claude_result},
    run::record::{run_dir, RunRecord},
};
use serde_json::{json, Value};
use std::path::Path;

/// Read the closed log of an admitted attempt rather than reusing its diagnostic tail.
fn admitted_stream(record: &Path, live_log: Option<&Value>) -> Option<String> {
    let path = record.with_file_name("live.log");
    if live_log?.as_str().map(Path::new) != Some(path.as_path()) {
        return None;
    }
    closed_stream(&path)
}

/// Read a bounded JSON stream within the protected run directory.
fn closed_stream(path: &Path) -> Option<String> {
    let run = path.parent()?;
    crate::evidence::regular(run.parent()?, true).ok()?;
    crate::evidence::regular(run, true).ok()?;
    crate::evidence::regular(path, false).ok()?;
    read_live_log(path)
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
        let Some(stream) = admitted_stream(record.path(), record.get("live_log")) else {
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
    let Some(fields) = native_fields(&stream, admitted, None) else {
        return;
    };
    let mut attempts = record.get("attempts").cloned().unwrap_or(json!([]));
    let Some(row) = attempt
        .checked_sub(1)
        .and_then(|index| attempts.as_array_mut()?.get_mut(index as usize))
        .filter(|row| row.is_object())
    else {
        return;
    };
    for (field, value) in fields.as_object().unwrap() {
        record.set(field, value.clone());
    }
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

/// Map Claude's structured init and successful result to the shared native witness fields.
fn native_fields(stream: &str, closed: bool, session: Option<&str>) -> Option<Value> {
    let mut last_result = None;
    let mut assistant_stop = Value::Null;
    let mut models = std::collections::BTreeSet::new();
    for line in stream.lines().filter(|line| !line.trim().is_empty()) {
        let frame: Value = match serde_json::from_str(line) {
            Ok(frame) => frame,
            Err(_) if closed => return None,
            Err(_) => continue,
        };
        let kind = frame["type"].as_str();
        let init = kind == Some("system") && frame["subtype"] == "init";
        if session.is_some_and(|id| {
            (init || matches!(kind, Some("assistant" | "result"))) && frame["session_id"] != id
        }) {
            return None;
        }
        if closed && kind == Some("result") {
            last_result = Some((frame, assistant_stop.clone()));
        } else if closed && kind == Some("assistant") && frame["message"]["stop_reason"].is_string()
        {
            assistant_stop = frame["message"]["stop_reason"].clone();
        } else if init {
            last_result = None;
            assistant_stop = Value::Null;
            if let Some(model) = frame["model"]
                .as_str()
                .filter(|model| !model.trim().is_empty())
            {
                models.insert(model.to_owned());
            }
        }
    }
    if models.len() != 1 {
        return None;
    }
    let model = models
        .into_iter()
        .next()
        .filter(|model| known_identity(model))?;
    let mut fields = json!({"served_model":model,"served_family":"anthropic",
        "witness_kind":"native_harness"});
    if closed {
        let (result, assistant_stop) = last_result?;
        successful_claude_result(&result)?;
        let stop = result
            .get("stop_reason")
            .filter(|value| !value.is_null())
            .unwrap_or(&assistant_stop);
        let finish = match stop {
            Value::Null => "stop",
            Value::String(reason) if matches!(reason.as_str(), "stop" | "end_turn") => reason,
            _ => return None,
        };
        fields["finish_reason"] = json!(finish);
    }
    Some(fields)
}

const PYTHON_NATIVE_REASON: &str = "claude structured native model metadata";

/// Locate the completed Python attempt, ignoring route entries that never launched.
fn python_attempt(record: &Value) -> Option<usize> {
    let chosen = &record["chosen_leg"];
    let attempts = record["attempts"].as_array()?;
    let index = attempts
        .iter()
        .rposition(|row| row["status"] != "skipped")?;
    let attempt = &attempts[index];
    (record["role"] == "review"
        && record["status"] == "completed"
        && record["exit_code"] == 0
        && record["ended"].is_number()
        && record["survivors"].is_null()
        && chosen["harness"] == "claude"
        && !crate::records::has_remote_receipt(record)
        && record["served_witness_reason"] == PYTHON_NATIVE_REASON
        && attempt["served_witness_reason"] == PYTHON_NATIVE_REASON
        && attempt["status"] == "completed"
        && attempt["leg"] == *chosen
        && attempt["served_family"] == record["served_family"]
        && matches!(
            record["served_family"].as_str(),
            Some("claude" | "anthropic")
        )
        && attempt["served_model"] == record["served_model"])
        .then_some(index)
}

/// Keep a completed Python seat pending until its supervisor can no longer write.
pub(crate) fn python_owner_pending(record: &Value) -> bool {
    python_attempt(record).is_some() && !python_owner_gone(record)
}

/// Only the supervisor's recorded process identity can prove its exit.
fn python_owner_gone(record: &Value) -> bool {
    #[cfg(target_os = "linux")]
    {
        record["supervisor_pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
            .zip(
                record["supervisor_pid_start"]
                    .as_u64()
                    .filter(|start| *start > 0),
            )
            .is_some_and(|(pid, start)| pg_spawnd::unix_process::pid_gone(pid, Some(start)))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = record;
        false
    }
}

/// Read the current terminal record only if it still describes the reported attempt.
fn matching_snapshot(path: &Path, reported: &Value, index: usize) -> Option<Value> {
    let record = crate::records::read_record_file(path).ok()?;
    (python_attempt(&record) == Some(index)
        && ["job_id", "session_id"]
            .iter()
            .all(|field| reported["attempts"][index][*field] == record["attempts"][index][*field])
        && [
            "run_id",
            "job_id",
            "ended",
            "head_sha",
            "chosen_leg",
            "served_model",
        ]
        .iter()
        .all(|field| reported[*field] == record[*field]))
    .then_some(record)
}

/// Match the finished attempt's session before consuming its saved stream.
fn python_stream_fields(path: &Path, record: &Value, index: usize) -> Option<Value> {
    let session = record["attempts"][index]["session_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())?;
    // Python retains the final attempt's raw stdout separately from the mixed live log.
    let raw = path.with_file_name("claude-stream.jsonl");
    let stream = match raw.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            admitted_stream(path, record.get("live_log"))
        }
        _ => closed_stream(&raw),
    };
    let fields = native_fields(&stream?, true, Some(session))?;
    (fields["served_model"] == record["served_model"]).then_some(fields)
}

/// Recover verdict evidence after the supervisor exits. Python's completion retry
/// service can still save the record after that exit.
pub(crate) fn recover_python_witness(state: &Path, reported: &Value) -> Option<Value> {
    let index = python_attempt(reported)?;
    let path = run_dir(state, reported["run_id"].as_str()?)
        .ok()?
        .join("record.json");
    let record = matching_snapshot(&path, reported, index)?;
    if !python_owner_gone(&record)
        || [&record, &record["attempts"][index]].iter().any(|row| {
            !row["witness_kind"].is_null()
                && !matches!(
                    row["witness_kind"].as_str(),
                    Some("native-claude" | "native_harness")
                )
        })
    {
        return None;
    }
    python_stream_fields(&path, &record, index)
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
                json!({"type":"assistant","message":{"stop_reason":"max_tokens"}})
            ),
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
