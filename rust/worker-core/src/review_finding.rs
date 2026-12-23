//! Recognize blocking findings in a seat answer, whatever verdict the seat concluded with.
use crate::review_split::{unquoted_lines, SeatVerdict};
use crate::review_text::{finding_head, AnswerDecision};

/// Normalize the severity header without stripping punctuation from its actual payload.
pub fn finding_payload(line: &str) -> Option<(&str, &str, bool)> {
    let (severity, payload) = finding_head(line)?;
    if !matches!(severity, "HIGH" | "MED" | "LOW") {
        return None;
    }
    let before = &line[..line.len() - payload.len() - severity.len()];
    let payload = payload.strip_prefix(':').unwrap_or(payload);
    let payload = [
        ("**", "**"),
        ("__", "__"),
        ("*", "*"),
        ("_", "_"),
        ("[", "]"),
    ]
    .into_iter()
    .find(|(open, _)| before.ends_with(open))
    .and_then(|(_, close)| payload.strip_prefix(close))
    .unwrap_or(payload);
    let payload = payload.strip_prefix(':').unwrap_or(payload).trim_start();
    Some((severity, payload, before.contains("FINDING:")))
}

/// Recognize a path by its structure rather than ordinary prose punctuation.
fn path_like(word: &str) -> bool {
    let mut parts = word.split(':');
    let path = parts.next().unwrap_or(word);
    let numbered = parts
        .next()
        .is_some_and(|line| line.trim_end_matches('`').parse::<u64>().is_ok());
    let name = path.rsplit('/').next().unwrap_or(path);
    numbered
        || path.contains('/')
        || name.rsplit_once('.').is_some_and(|(stem, extension)| {
            !stem.is_empty()
                && !extension.is_empty()
                && extension
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
}

/// A HIGH or MED line that names a finding. Ordinary severity prose such as `HIGH: none` is not one.
pub fn blocking_finding(line: &str) -> bool {
    let Some(("HIGH" | "MED", payload, explicit)) = finding_payload(line) else {
        return false;
    };
    explicit || payload.starts_with('`') || payload.split_whitespace().next().is_some_and(path_like)
}

/// A pass that reports a blocking finding counts as a request for changes.
pub fn with_findings(decision: AnswerDecision, answer: &str) -> AnswerDecision {
    if decision == AnswerDecision::Review(SeatVerdict::Pass)
        && unquoted_lines(answer).any(blocking_finding)
    {
        return AnswerDecision::Review(SeatVerdict::RequestChanges);
    }
    decision
}
