//! Validate and bind the native review verdict to its reviewed head.
use pg_worker_core::review_split::unquoted_lines;
use serde_json::{json, Value};

/// Identify terminal admission diagnostics emitted by the review planner and seat queue.
pub(crate) fn seat_refusal(reason: &str) -> bool {
    [
        "two distinct review families unavailable",
        "seat_queue_timeout:",
        "seat_leg_limited:",
        "review_deadline:",
    ]
    .iter()
    .any(|diagnostic| reason.contains(diagnostic))
}

/// Structured verdict of one review text bound to `head`: the last VERDICT line decides and
/// must be canonical. ACCEPT requires changed-file evidence and a change request requires an
/// unquoted finding. A `HEAD: <sha>` that names another head invalidates either verdict.
pub(crate) fn review_verdict(text: &str, head: &str, paths: &[String]) -> Value {
    let weak = |reason: &str| {
        let mut result = json!({"verdict":"no_verdict","status":"no_verdict","reason":reason,"head":head,"text":text});
        if let Some(finding) = unquoted_lines(text).find(|line| crate::pre_review::is_finding(line))
        {
            result["first_finding"] = json!(pg_worker_core::redact::redact(finding.trim()));
        }
        result
    };
    let other_head = text.lines().any(|line| {
        line.trim()
            .strip_prefix("HEAD: ")
            .is_some_and(|sha| sha.len() == 40 && sha != head)
    });
    if other_head {
        return weak("review names another head");
    }
    let Some(line) = text
        .lines()
        .rev()
        .find(|l| l.to_ascii_uppercase().contains("VERDICT"))
    else {
        return weak("no verdict line");
    };
    let verdict = match line.trim() {
        "VERDICT: ACCEPT" => "ACCEPT",
        "VERDICT: REQUEST_CHANGES" | "VERDICT: REJECT" => "REQUEST_CHANGES",
        _ => return weak("non-canonical verdict line"),
    };
    if unquoted_lines(text).any(crate::pre_review::finding_lacks_entry_point) {
        return weak("finding missing entry point");
    }
    let has_evidence = if verdict == "ACCEPT" {
        crate::review_artifacts::has_repository_evidence(text, paths)
    } else {
        unquoted_lines(text).any(crate::pre_review::is_finding)
    };
    if !has_evidence {
        return weak("weak_verdict");
    }
    let tested = crate::review_test_evidence::reported(text).is_some();
    json!({"verdict":verdict,"head":head,"text":text,"tested":tested})
}

/// Include the first finding from a refused result, including grouped reviews.
pub(crate) fn weak_diagnostic(result: &Value) -> String {
    let reason = result["reason"].as_str().unwrap_or("weak_verdict");
    let finding = result["first_finding"].as_str().or_else(|| {
        result["seats"]
            .as_array()?
            .iter()
            .find_map(|seat| seat["first_finding"].as_str())
    });
    finding.map_or_else(|| reason.to_owned(), |line| format!("{reason}: {line}"))
}
