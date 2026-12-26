//! Validate and bind the native review verdict to its reviewed head.
use pg_worker_core::{
    review_split::{key_tail, normalize_head_tail, unquoted_lines, SeatVerdict},
    review_text::{classify_answer, last_verdict_line, AnswerDecision},
};
use serde_json::{json, Value};

/// A seat's recorded refusal to count an acceptance without test evidence.
pub(crate) const TESTS_UNAVAILABLE: &str = "review_tests_unavailable";

/// Whether an otherwise missing verdict is explained entirely by missing test evidence.
pub(crate) fn missing_driver_tests(review: &Value) -> bool {
    if review["verdict"] != "no_verdict"
        || (review["review_parts_receipt"].is_object()
            && review["unfilled_scopes"].as_u64() != Some(0))
    {
        return false;
    }
    let Some(seats) = review["seats"].as_array() else {
        return review["reason"] == TESTS_UNAVAILABLE;
    };
    let mut missing = seats
        .iter()
        .filter(|seat| seat["verdict"] != "ACCEPT")
        .peekable();
    missing.peek().is_some() && missing.all(|seat| seat["reason"] == TESTS_UNAVAILABLE)
}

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
    let other_head = unquoted_lines(text).any(|line| {
        key_tail(line, "HEAD").is_some_and(|sha| {
            let sha = normalize_head_tail(sha);
            sha.len() == 40 && sha != head
        })
    });
    if other_head {
        return weak("review names another head");
    }
    let Some(line) = last_verdict_line(text).map(str::trim) else {
        return weak("no verdict line");
    };
    if matches!(line, "VERDICT: ACCEPT" | "VERDICT: PASS")
        && record["verdict"] == "no_verdict"
        && record["reason"] == TESTS_UNAVAILABLE
    {
        return weak(TESTS_UNAVAILABLE);
    }
    let decision = classify_answer(record, text);
    let verdict = match (line, decision) {
        ("VERDICT: ACCEPT", Some(AnswerDecision::Review(SeatVerdict::Pass))) => "ACCEPT",
        ("VERDICT: PASS", Some(AnswerDecision::Review(SeatVerdict::Pass)))
            if crate::checked_run_result::requires_checked(record) =>
        {
            "ACCEPT"
        }
        (
            "VERDICT: REQUEST_CHANGES" | "VERDICT: REJECT",
            Some(AnswerDecision::Review(SeatVerdict::RequestChanges)),
        ) => "REQUEST_CHANGES",
        (
            "VERDICT: ACCEPT" | "VERDICT: PASS",
            Some(
                AnswerDecision::GuardFailure | AnswerDecision::Review(SeatVerdict::RequestChanges),
            ),
        ) => return weak("verdict rejected by run guard"),
        ("VERDICT: ACCEPT" | "VERDICT: REQUEST_CHANGES" | "VERDICT: REJECT", None) => {
            return weak("review answer has no usable verdict");
        }
        _ => return weak("non-canonical verdict line"),
    };
    if verdict == "ACCEPT" && !crate::review_artifacts::has_repository_evidence(text, paths) {
        return weak("weak_verdict");
    }
    if unquoted_lines(text).any(crate::pre_review::finding_lacks_entry_point) {
        return weak("finding missing entry point");
    }
    let tested = crate::review_test_evidence::reported(text).is_some();
    json!({"verdict":verdict,"head":head,"text":text,"tested":tested})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guard that withheld a vote for lack of tests supplies a specific retry decision.
    #[test]
    fn native_review_keeps_the_test_evidence_gap() {
        let record = json!({"verdict":"no_verdict","reason":"review_tests_unavailable"});
        for vote in ["ACCEPT", "PASS"] {
            let text = format!(
                "FILES READ: src/item.rs\nTESTS: none: command tool absent\nVERDICT: {vote}"
            );
            let result = review_record_answer(&record, &text, "head", &["src/item.rs".into()]);
            assert_eq!(result["verdict"], "no_verdict");
            assert_eq!(result["reason"], "review_tests_unavailable");
        }
    }

    /// A syntactically valid approval can be downgraded by the run guard.
    #[test]
    fn native_review_names_guard_rejections() {
        for stored in ["fail", "halt", "request_changes"] {
            for token in ["ACCEPT", "PASS"] {
                let answer = format!("FILES READ: src/item.rs\nVERDICT: {token}\n");
                let paths = ["src/item.rs".into()];
                let result =
                    review_record_answer(&json!({"verdict":stored}), &answer, "head", &paths);
                assert_eq!(result["verdict"], "no_verdict");
                assert_eq!(result["reason"], "verdict rejected by run guard");
            }
        }
    }

    /// Example verdicts and incidental mentions cannot override a canonical vote.
    #[test]
    fn native_review_ignores_quoted_verdict_lines() {
        let answer = "VERDICT: REQUEST_CHANGES\n```text\nVERDICT: ACCEPT\n```\nThe example verdict uses ACCEPT.";
        assert_eq!(
            review_verdict(answer, "head", &[])["verdict"],
            "REQUEST_CHANGES"
        );
    }
}
