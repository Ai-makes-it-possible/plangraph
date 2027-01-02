//! Capture response-side review model identity for one terminal attempt.
use pg_worker_core::{
    review_run::read_live_log,
    review_text::{known_identity, successful_claude_result},
    run::{
        lifecycle,
        record::{run_dir, RunRecord},
    },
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
    let Some(fields) = native_fields(&stream, admitted) else {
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
fn native_fields(stream: &str, closed: bool) -> Option<Value> {
    let mut last_result = None;
    let mut models = std::collections::BTreeSet::new();
    for line in stream.lines().filter(|line| !line.trim().is_empty()) {
        let frame: Value = match serde_json::from_str(line) {
            Ok(frame) => frame,
            Err(_) if closed => return None,
            Err(_) => continue,
        };
        if closed && frame["type"] == "result" {
            last_result = Some(frame);
        } else if frame["type"] == "system" && frame["subtype"] == "init" {
            last_result = None;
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
        let result = last_result.as_ref()?;
        successful_claude_result(result)?;
        let finish = match &result["stop_reason"] {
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

/// Reuse the native Claude witness at the boundary where Rust consumes a Python review.
pub(crate) fn recover_python_witness(state: &Path, reported: &Value) -> Option<Value> {
    recover_with_publisher(state, reported, lifecycle::publish_recovered)
}

/// Read the current terminal record only if it still describes the reported attempt.
fn matching_snapshot(path: &Path, reported: &Value, index: usize) -> Option<Value> {
    let record = crate::records::read_record_file(path).ok()?;
    (python_attempt(&record) == Some(index)
        && reported["attempts"][index]["job_id"] == record["attempts"][index]["job_id"]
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

/// Recover the model and finish reason from the saved stream for this run.
fn python_stream_fields(path: &Path, record: &Value) -> Option<Value> {
    // Python retains the final attempt's raw stdout separately from the mixed live log.
    let raw = path.with_file_name("claude-stream.jsonl");
    let stream = match raw.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            admitted_stream(path, record.get("live_log"))
        }
        _ => closed_stream(&raw),
    };
    let fields = stream
        .as_deref()
        .and_then(|stream| native_fields(stream, true))?;
    (fields["served_model"] == record["served_model"]).then_some(fields)
}

type PublishSnapshot = fn(&Path, &Path, &Value, &Value) -> std::io::Result<()>;

/// Validate the saved stream and conditionally publish its witness.
fn recover_with_publisher(
    state: &Path,
    reported: &Value,
    publish: PublishSnapshot,
) -> Option<Value> {
    use crate::checked_run_result::serving_witness;

    let index = python_attempt(reported)?;
    let directory = run_dir(state, reported["run_id"].as_str()?).ok()?;
    let path = directory.join("record.json");
    let mut before = matching_snapshot(&path, reported, index)?;
    let mut fields = None;
    let mut writes = 0;
    loop {
        let attempt = &before["attempts"][index];
        if let Some(proof) = serving_witness(attempt) {
            return Some(proof);
        }
        if [&before, attempt]
            .iter()
            .any(|row| !row["witness_kind"].is_null() && row["witness_kind"] != "native-claude")
        {
            return None;
        }
        if fields.is_none() {
            fields = Some(python_stream_fields(&path, &before)?);
        }
        let mut after = before.clone();
        for (field, value) in fields.as_ref()?.as_object()? {
            after[field] = value.clone();
            after["attempts"][index][field] = value.clone();
        }
        if writes == 2 {
            // A busy journal cannot invalidate serving proof from a matching terminal run.
            return serving_witness(&after["attempts"][index]);
        }
        writes += 1;
        let _ = publish(state, &path, &before, &after);
        // Python may have added completion data while Rust was publishing the witness.
        before = matching_snapshot(&path, reported, index)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Python can write its completion after Rust reads the terminal record.
    #[test]
    fn reader_fault_regression_retries_after_python_completion() {
        let state = tempfile::tempdir().unwrap();
        let directory = state.path().join("runs/run-python");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("record.json");
        let attempt = json!({"status":"completed","job_id":"fixture-job",
            "leg":{"harness":"claude","id":"fixture"},"served_model":"claude-fixture",
            "served_family":"claude","served_witness_reason":PYTHON_NATIVE_REASON});
        let reported = json!({"run_id":"run-python","role":"review","status":"completed",
            "ended":1.0,"exit_code":0,"chosen_leg":attempt["leg"],"attempts":[attempt],
            "served_model":"claude-fixture","served_family":"claude",
            "served_witness_reason":PYTHON_NATIVE_REASON});
        std::fs::write(&path, reported.to_string()).unwrap();
        let init = json!({"type":"system","subtype":"init","model":"claude-fixture"});
        let result = json!({"type":"result","subtype":"success","is_error":false,
            "stop_reason":"end_turn","result":"VERDICT: ACCEPT"});
        std::fs::write(
            directory.join("claude-stream.jsonl"),
            format!("{init}\n{result}\n"),
        )
        .unwrap();

        let proof =
            recover_with_publisher(state.path(), &reported, |state, path, before, after| {
                if before["completion"].is_null() {
                    let mut current = before.clone();
                    current["completion"] = json!({"answer":"VERDICT: ACCEPT"});
                    pg_worker_core::run::record_io::atomic_write_private(
                        path,
                        current.to_string().as_bytes(),
                    )?;
                }
                lifecycle::publish_recovered(state, path, before, after)
            });

        let proof = proof.expect("completion update must preserve the validated witness");
        assert_eq!(proof["kind"], "native_harness");
        let updated = crate::records::read_record_file(&path).ok().unwrap();
        assert_eq!(updated["completion"]["answer"], "VERDICT: ACCEPT");
        assert_eq!(updated["witness_kind"], proof["kind"]);
        assert_eq!(
            crate::checked_run_result::serving_witness(&updated["attempts"][0]),
            Some(proof)
        );
    }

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
