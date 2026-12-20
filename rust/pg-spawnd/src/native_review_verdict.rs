//! Validate and bind the native review verdict to its reviewed head.
use pg_worker_core::{review_split::SeatVerdict, review_text::answer_verdict};
use serde_json::{json, Value};

/// Evaluate an unguarded answer for the native verdict tests.
#[cfg(test)]
pub(crate) fn review_verdict(text: &str, head: &str, paths: &[String]) -> Value {
    review_record_answer(&Value::Null, text, head, paths)
}

/// Structured verdict of one review text bound to `head`: the last VERDICT line decides and
/// must be canonical; a `HEAD: <sha>` line naming another head, or an ACCEPT that names no
/// changed file, is `no_verdict`.
pub(crate) fn review_record_answer(
    record: &Value,
    text: &str,
    head: &str,
    paths: &[String],
) -> Value {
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
    let verdict = match (line.trim(), answer_verdict(record, text)) {
        ("VERDICT: ACCEPT", Some(SeatVerdict::Pass)) => "ACCEPT",
        ("VERDICT: REQUEST_CHANGES" | "VERDICT: REJECT", Some(SeatVerdict::RequestChanges)) => {
            "REQUEST_CHANGES"
        }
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
