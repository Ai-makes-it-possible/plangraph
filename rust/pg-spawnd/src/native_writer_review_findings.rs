//! Bind follow-up verdicts to the findings that required a writer fix.
use pg_worker_core::{review_split::unquoted_lines, run::record_io::atomic_write_private};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

/// Only actionable reviewer findings require an explicit disposition.
fn findings(text: &str) -> impl Iterator<Item = &str> {
    unquoted_lines(text).filter(|line| crate::pre_review::finding_description(line).is_some())
}

/// Attach the finding inventory. The versioned brief supplies bounded writer artifacts.
pub(super) fn append_protocol(prompt: &mut String, previous: &str) {
    let rows = findings(previous).collect::<Vec<_>>();
    if rows.is_empty() {
        return;
    }
    prompt.push_str("\nFor each earlier finding your assignment covers, include FINDING-RESOLVED N | <specific fix or refutation evidence> on its own line before your verdict. Report any still-open finding again with its citation. Earlier findings by number:\n");
    for (index, row) in rows.iter().enumerate() {
        prompt.push_str(&format!("{}. {row}\n", index + 1));
    }
}

/// Count the dispositions a split follow-up must provide before publishing approval.
pub(super) fn disposition_count(previous: &str) -> usize {
    findings(previous).count()
}

/// Read current dispositions from unquoted protocol lines.
pub(crate) fn dispositions(text: &str) -> impl Iterator<Item = usize> + '_ {
    unquoted_lines(text).filter_map(|line| {
        let (number, evidence) = line.strip_prefix("FINDING-RESOLVED ")?.split_once('|')?;
        (!evidence.trim().is_empty())
            .then(|| number.trim().parse().ok())
            .flatten()
    })
}

/// Keep open findings actionable even when the current answer omits them.
pub(super) fn preserve(
    result: &mut Value,
    previous: &str,
    reviews: &Path,
    tag: &str,
) -> Result<(), String> {
    let text = result["text"].as_str().unwrap_or_default();
    let addressed: BTreeSet<_> = dispositions(text).collect();
    let delivered: BTreeSet<_> = findings(text).collect();
    let open: Vec<_> = findings(previous)
        .enumerate()
        .filter(|(index, _)| !addressed.contains(&(index + 1)))
        .map(|(_, line)| line)
        .collect();
    if open.is_empty()
        || !matches!(
            result["verdict"].as_str(),
            Some("ACCEPT" | "REQUEST_CHANGES")
        )
    {
        return Ok(());
    }
    let head = result["head"].as_str().ok_or("review result has no head")?;
    let omitted = open
        .into_iter()
        .filter(|line| !delivered.contains(line))
        .collect::<Vec<_>>();
    let text = format!("Earlier findings still requiring a disposition\n{}\n\n{text}\n\nHEAD: {head}\nVERDICT: REQUEST_CHANGES\n", omitted.join("\n"));
    let path = reviews.join(format!("{tag}-open-findings.txt"));
    atomic_write_private(&path, text.as_bytes()).map_err(|error| error.to_string())?;
    if result["verdict"] == "ACCEPT"
        && result["run_id"].is_string()
        && result["review_comparisons"].is_null()
        && result["seat_group"].is_null()
    {
        let mut seat = result.as_object().unwrap().clone();
        seat.remove("text");
        seat.remove("path");
        result["review_comparisons"] = json!([seat]);
    }
    result["verdict"] = json!("REQUEST_CHANGES");
    result.as_object_mut().unwrap().remove("accepted_at");
    result["path"] = json!(path);
    result["text"] = json!(text);
    Ok(())
}

#[test]
fn native_review_findings_require_an_explicit_disposition() {
    let dir = tempfile::tempdir().unwrap();
    let previous = "FINDING: MED src.rs:42 earlier defect - ENTRY POINT api.rs:20";
    let mut prompt = String::new();
    append_protocol(&mut prompt, previous);
    assert!(prompt.contains(&format!("1. {previous}")));

    let mut missing = json!({"head":"fixture","verdict":"ACCEPT","text":"VERDICT: ACCEPT"});
    preserve(&mut missing, previous, dir.path(), "missing").unwrap();
    assert_eq!(missing["verdict"], "REQUEST_CHANGES");
    assert!(missing["text"].as_str().unwrap().contains(previous));
    let mut resolved = json!({"head":"fixture","verdict":"ACCEPT",
        "text":"FINDING-RESOLVED 1 | api.rs:20 validates the range\nVERDICT: ACCEPT"});
    preserve(&mut resolved, previous, dir.path(), "resolved").unwrap();
    assert_eq!(resolved["verdict"], "ACCEPT");
}
