//! Validate and bind the native review verdict to its reviewed head.
use pg_worker_core::{
    review_split::{unquoted_lines, SeatVerdict},
    review_text::{classify_answer, last_verdict_line, AnswerDecision},
};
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
        json!({"head":head,"run_id":id,"status":"no_verdict","verdict":"no_verdict","reason":reason,
            "finalized_weak":true}),
    )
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
    let weak = |reason: &str| {
        let mut result = json!({"verdict":"no_verdict","status":"no_verdict","reason":reason,"head":head,"text":text});
        if let Some(finding) = unquoted_lines(text).find(|line| crate::pre_review::is_finding(line))
        {
            result["first_finding"] = json!(pg_worker_core::redact::redact(finding.trim()));
        }
        result
    };
    let muse = crate::muse::is_muse(&record["chosen_leg"]);
    let other_head = unquoted_lines(text).any(|line| {
        line.trim()
            .strip_prefix("HEAD: ")
            .is_some_and(|sha| sha.len() == 40 && sha != head)
    });
    if other_head {
        return weak("review names another head");
    }
    let Some(line) = last_verdict_line(text).map(str::trim) else {
        return weak("no verdict line");
    };
    let decision = classify_answer(record, text);
    let verdict = match (line, decision) {
        ("VERDICT: ACCEPT", Some(AnswerDecision::Review(SeatVerdict::Pass))) => "ACCEPT",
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
        ("VERDICT: PASS", Some(AnswerDecision::Review(SeatVerdict::Pass))) if muse => "ACCEPT",
        ("VERDICT: FAIL", Some(AnswerDecision::Review(SeatVerdict::Fail))) if muse => {
            "REQUEST_CHANGES"
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Muse aliases are accepted only for its receipts and still require verdict evidence.
    #[test]
    fn muse_verdict_aliases_are_accepted_only_for_muse_receipts() {
        let state = tempfile::tempdir().unwrap();
        let head = "b".repeat(40);
        let paths = ["caller.rs".to_owned()];
        let finding = "MED caller.rs:2 - stale result - ENTRY POINT src/entry.rs:9\n";
        for (harness, answer, evidence, expected) in [
            ("muse", "PASS", "", "ACCEPT"),
            ("muse", "FAIL", finding, "REQUEST_CHANGES"),
            ("muse", "ACCEPT", "", "ACCEPT"),
            ("muse", "REQUEST_CHANGES", finding, "REQUEST_CHANGES"),
            ("opencode", "PASS", "", "no_verdict"),
            ("muse", "FAIL", "", "no_verdict"),
        ] {
            let record = json!({"head_sha":head,"host":"fixture","overflow_remote":true,
                "chosen_leg":{"harness":harness,"tool_mode":"tools"},
                "stdout_tail":format!("HEAD: {head}\nFILES READ: caller.rs\n{evidence}VERDICT: {answer}")});
            let result = crate::native_writer_host::review_record_verdict(
                state.path(),
                &record,
                &head,
                &paths,
                None,
            )
            .unwrap();
            assert_eq!(result["verdict"], expected, "{result}");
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
        let answer = "MED caller.rs:2 - stale result - ENTRY POINT src/entry.rs:9\nVERDICT: REQUEST_CHANGES\n```text\nVERDICT: ACCEPT\n```\nThe example verdict uses ACCEPT.";
        assert_eq!(
            review_verdict(answer, "head", &[])["verdict"],
            "REQUEST_CHANGES"
        );
    }
}
