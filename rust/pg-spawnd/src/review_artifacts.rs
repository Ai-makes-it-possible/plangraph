//! Private review-seat bridge; unknown or incomplete output never becomes ACCEPT.
use crate::evidence::{regular, EvidenceError};
use pg_worker_core::review_run;
use pg_worker_core::review_split::SeatVerdict;
use pg_worker_core::review_text::{
    answer_verdict, is_diagnostic_review, last_verdict_line, record_answer, render_review,
};
use pg_worker_core::run::{
    record::{run_dir, RunRecord, Status},
    record_io::atomic_write_private,
};
use serde_json::{json, Value};

pub(crate) use pg_worker_core::review_text::DIAGNOSTIC_REVIEW_TEXT;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
fn directory(state: &Path, record: &Value) -> Result<PathBuf, EvidenceError> {
    let dir = run_dir(
        state,
        record["run_id"].as_str().ok_or(EvidenceError::Invalid)?,
    )
    .map_err(|_| EvidenceError::Invalid)?;
    regular(&state.join("runs"), true)?;
    regular(&dir, true)?;
    Ok(dir)
}
pub(crate) fn review_text(state: &Path, record: &Value) -> Result<String, EvidenceError> {
    let dir = directory(state, record)?;
    let path = dir.join("live.log");
    let agy = record["attempts"]
        .as_array()
        .and_then(|a| a.last())
        .is_some_and(|a| a["leg"]["harness"] == "agy" && crate::cli_review::eligible(&a["leg"]))
        && record["status"] != "dry_run";
    let diagnostic = |details: &str| {
        if agy {
            let detail: String = details
                .chars()
                .rev()
                .take(8192)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            let stderr: String = record["stderr_tail"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(8192)
                .collect();
            Ok(format!("Agy review unavailable: empty, failed or unsupported output.\nDiagnostics (untrusted): {}\nVERDICT: FAIL\nTEST_GAMING: yes\n", json!({"log":detail, "stderr":stderr})))
        } else {
            Ok(DIAGNOSTIC_REVIEW_TEXT.into())
        }
    };
    if record["live_log"].as_str().map(Path::new) != Some(path.as_path()) {
        return diagnostic("");
    }
    regular(&path, false)?;
    let Some(text) = review_run::read_live_log(&path)? else {
        return diagnostic("");
    };
    if !text.ends_with('\n') {
        return diagnostic(&text);
    }
    match render_review(record, &text) {
        Some(result) if !result.is_empty() && (!agy || !result.trim().is_empty()) => {
            Ok(with_sandbox_test_status(record, result))
        }
        _ => diagnostic(&text),
    }
}

/// Recover an ordinary review answer using its legacy archive and tail sources.
pub(crate) fn legacy_native_answer(state: &Path, record: &Value) -> Result<String, String> {
    use pg_worker_core::changelog_docs::text_lines;
    if !record["rendered_review_answer"].is_null() {
        if !record["stdout_tail"].is_null() {
            return Err("stored review answers disagree or are unreadable".into());
        }
        if let Some(answer) = record["rendered_review_answer"].as_str() {
            return Ok(with_sandbox_test_status(record, answer.to_owned()));
        }
    }
    if record["overflow_remote"] == true {
        let tail = record["stdout_tail"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        return Ok(with_sandbox_test_status(record, tail));
    }
    let rendered =
        review_text(state, record).map_err(|_| "review run record unreadable".to_owned())?;
    let canonical = |text: &str| {
        text_lines(text).any(|line| {
            matches!(
                line.trim(),
                "VERDICT: ACCEPT" | "VERDICT: REQUEST_CHANGES" | "VERDICT: REJECT"
            )
        })
    };
    match record["stdout_tail"].as_str() {
        Some(tail) if !canonical(&rendered) && canonical(tail) => {
            Ok(with_sandbox_test_status(record, tail.to_owned()))
        }
        _ => Ok(rendered),
    }
}

fn rendered(text: &str) -> Option<&str> {
    (!is_diagnostic_review(text)).then_some(text)
}

/// Recover a closed harness answer or dissent from the published review artifact.
pub(crate) fn archived_answer(state: &Path, record: &Value) -> Option<String> {
    if let Some(text) = review_text(state, record)
        .ok()
        .filter(|text| rendered(text).is_some())
    {
        return Some(text);
    }
    let seat = directory(state, record).ok()?.join("seat");
    regular(&seat, true).ok()?;
    let path = seat.join("review.txt");
    regular(&path, false).ok()?;
    let answer = review_run::read_live_log(&path).ok().flatten()?;
    // The text-only artifact can retain dissent. Approval needs the original answer source.
    (rendered(&answer).is_some() && answer_verdict(record, &answer) != Some(SeatVerdict::Pass))
        .then_some(answer)
}

/// Save the completed review's reader result and existing seat artifacts.
pub(crate) fn publish(
    state: &Path,
    record: &mut RunRecord,
    status: Status,
    allow_shas: &BTreeSet<String>,
) {
    let value = record.to_value();
    let text = review_text(state, &value).unwrap_or_else(|_| DIAGNOSTIC_REVIEW_TEXT.into());
    let answer = rendered(&text);
    if !matches!(status, Status::DryRun | Status::Cancelled) {
        let diagnostic = if value["review_binding"].is_object() || value["review_group"].is_object()
        {
            answer.unwrap_or_default().to_owned()
        } else {
            record_answer(&value).unwrap_or_else(|| answer.unwrap_or_default().into())
        };
        record.set(
            "review_result",
            json!(crate::review_health::classify(&value, &diagnostic)),
        );
    }
    if status == Status::Completed {
        crate::checked_run_result::publish(state, record, &value, answer, allow_shas);
        match review_run::report(&value, answer) {
            Ok(report) => record.set("review_verdict", report["verdict"].clone()),
            Err(error) => record.set("review_reader_error", json!(error)),
        }
    }
    if write_review_artifacts_with_allowlist(state, &value, &text, allow_shas).is_ok() {
        record.set("seat_dir", json!(record.path().with_file_name("seat")));
    } else {
        record.set(
            "review_artifact_error",
            json!("review artifacts unavailable"),
        );
    }
}

pub(crate) fn with_sandbox_test_status(record: &Value, review: String) -> String {
    let Some(events) = record["events"].as_array() else {
        return review;
    };
    // A quota fallthrough appends a new launch spec to the same run record.
    let Some(job) = events
        .iter()
        .rfind(|event| event["event"] == "launch_spec")
        .and_then(|event| event["python_job_id"].as_str())
    else {
        return review;
    };
    let host = events
        .iter()
        .find(|event| event["event"] == "sandbox_unavailable" && event["python_job_id"] == job)
        .and_then(|event| event["host"].as_str());
    match host {
        Some(host) => crate::review_test_evidence::set_tests_line(
            review,
            &format!("TESTS: none: sandbox unavailable on {host}"),
        ),
        None => review,
    }
}
/// A native ACCEPT needs a changed file on its `FILES READ:` line and cannot disavow tool access.
pub(crate) fn has_repository_evidence(text: &str, paths: &[String]) -> bool {
    static NO_TOOLS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let disavowed = NO_TOOLS
        .get_or_init(|| regex::Regex::new(
            r"(?i)\b(?:no (?:repository|repo|shell|test) (?:access|tools?)[, .]|no (?:tools?|tool access)\b|no repository, shell|(?:without|could not|couldn't) access (?:to )?(?:the )?(?:repo(?:sitory)?|tools?)\b|only (?:the )?inline diff\b)"
        ).unwrap())
        .is_match(text);
    !disavowed
        && pg_worker_core::review_split::files_read_text(text)
            .is_some_and(|files| crate::review_citation::names_path(&files, paths))
}

#[cfg(test)]
pub(crate) fn write_review_artifacts(
    state: &Path,
    record: &Value,
    review: &str,
) -> Result<(), EvidenceError> {
    write_review_artifacts_with_allowlist(state, record, review, &Default::default())
}
pub(crate) fn write_review_artifacts_with_allowlist(
    state: &Path,
    record: &Value,
    review: &str,
    allow_shas: &std::collections::BTreeSet<String>,
) -> Result<(), EvidenceError> {
    let seat = directory(state, record)?.join("seat");
    regular(&seat, true)?;
    let mut evidence = json!({});
    evidence["tested"] = json!(crate::review_test_evidence::reported(review).is_some());
    for key in [
        "served_model",
        "requested_model",
        "finish_reason",
        "verdict",
        "test_gaming",
        "correlation_id",
        "prompt_sha256",
        "witness_kind",
        "request_side_model",
    ] {
        evidence[key] = record[key].clone();
    }
    // Never promote a requested model to a served-model witness.
    if record["served_model"].is_null() && record["witness_kind"].is_null() {
        evidence["served_model"] = json!("unwitnessed");
        evidence["requested_model"] = Value::Null;
    }
    let known = |key: &str| {
        record[key]
            .as_str()
            .is_some_and(pg_worker_core::review_text::known_identity)
    };
    let passing = matches!(record["finish_reason"].as_str(), Some("stop" | "end_turn"))
        && known("served_model")
        && known("witness_kind")
        && (record["test_gaming"] == false || record["test_gaming"] == "no");
    // Only exact canonical lines can authorize PASS; a later verdict-like line
    // invalidates an earlier decision rather than falling back to it.
    let accepts = last_verdict_line(review) == Some("VERDICT: PASS")
        && answer_verdict(record, review) == Some(SeatVerdict::Pass);
    let tests_missing =
        crate::review_test_evidence::required(&record["chosen_leg"]) && evidence["tested"] != true;
    if !passing
        || !accepts
        || tests_missing
        || !pg_worker_core::review_split::has_files_read(review)
    {
        evidence["verdict"] = json!("HALT");
    }
    for (name, bytes) in [
        (
            "review.txt",
            pg_worker_core::redact::redact_with_allowlist(review, allow_shas).into_bytes(),
        ),
        (
            "evidence.json",
            pg_worker_core::redact::redact(&evidence.to_string()).into_bytes(),
        ),
    ] {
        let path = seat.join(name);
        regular(&path, false)?;
        atomic_write_private(&path, &bytes)?;
    }
    Ok(())
}
#[cfg(test)]
#[path = "review_artifacts_tests.rs"]
mod tests;
