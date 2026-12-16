//! Validate and bind the native review verdict to its reviewed head.
use serde_json::{json, Value};

/// Structured verdict of one review text bound to `head`: the last VERDICT line decides and
/// must be canonical; a `HEAD: <sha>` line naming another head, or an ACCEPT that names no
/// changed file, is `no_verdict`.
pub(crate) fn review_verdict(text: &str, head: &str, paths: &[String]) -> Value {
    review_verdict_for_harness(text, head, paths, false)
}

/// Validate a verdict and recognize the historical PASS and FAIL aliases for Muse receipts.
pub(crate) fn review_verdict_for_harness(
    text: &str,
    head: &str,
    paths: &[String],
    muse: bool,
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
    let verdict = match line.trim() {
        "VERDICT: ACCEPT" => "ACCEPT",
        "VERDICT: REQUEST_CHANGES" | "VERDICT: REJECT" => "REQUEST_CHANGES",
        "VERDICT: PASS" if muse => "ACCEPT",
        "VERDICT: FAIL" if muse => "REQUEST_CHANGES",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muse_verdict_aliases_are_accepted_only_for_muse_receipts() {
        let state = tempfile::tempdir().unwrap();
        let head = "b".repeat(40);
        let paths = ["caller.rs".to_owned()];
        for (harness, answer, expected) in [
            ("muse", "PASS", "ACCEPT"),
            ("muse", "FAIL", "REQUEST_CHANGES"),
            ("muse", "ACCEPT", "ACCEPT"),
            ("muse", "REQUEST_CHANGES", "REQUEST_CHANGES"),
            ("opencode", "PASS", "no_verdict"),
        ] {
            let record = json!({"head_sha":head,"host":"fixture","overflow_remote":true,
                "chosen_leg":{"harness":harness,"tool_mode":"tools"},
                "stdout_tail":format!("HEAD: {head}\nFILES READ: caller.rs\nVERDICT: {answer}")});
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
}
