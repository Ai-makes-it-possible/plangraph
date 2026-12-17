//! Validate and bind the native review verdict to its reviewed head.
use serde_json::{json, Value};

/// Preserve a launched seat's weak verdict after the finalizer marks its receipt failed.
pub(crate) fn finalized_weak_review(record: &Value, head: &str) -> Option<Value> {
    let id = record["run_id"]
        .as_str()
        .filter(|id| pg_worker_core::run::record::valid_run_id(id))?;
    if record["role"] != "review"
        || record["head_sha"] != head
        || record["review_status"] != "no_verdict"
        || record["exit_code"] != 6
        || !record["started"].is_number()
        || !record["ended"].is_number()
        || !pg_worker_core::run_finished(record).unwrap_or(false)
    {
        return None;
    }
    let reason =
        pg_worker_core::redact::redact(record["reason"].as_str().unwrap_or("weak_verdict"));
    Some(
        json!({"head":head,"run_id":id,"status":"no_verdict","verdict":"no_verdict","reason":reason}),
    )
}

/// Structured verdict of one review text bound to `head`: the last VERDICT line decides and
/// must be canonical; a `HEAD: <sha>` line naming another head, or an ACCEPT that names no
/// changed file, is `no_verdict`.
pub(crate) fn review_verdict(text: &str, head: &str, paths: &[String]) -> Value {
    let weak = |reason: &str| json!({"verdict":"no_verdict","status":"no_verdict","reason":reason,"head":head,"text":text});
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
    if verdict == "ACCEPT" && !crate::review_artifacts::has_repository_evidence(text, paths) {
        return weak("weak_verdict");
    }
    if pg_worker_core::review_split::unquoted_lines(text)
        .any(crate::pre_review::finding_lacks_entry_point)
    {
        return weak("finding missing entry point");
    }
    let tested = crate::review_test_evidence::reported(text).is_some();
    json!({"verdict":verdict,"head":head,"text":text,"tested":tested})
}
