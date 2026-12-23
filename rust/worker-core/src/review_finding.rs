//! Read one seat answer: the findings it cites and the verdict they leave it with. The join, the
//! stored receipt and the Keeper attribution all read answers here.
use crate::review_split::{unquoted_lines, valid_diff_path, ReviewManifest, SeatVerdict};
use crate::review_text::AnswerDecision;
use crate::review_text::{classify_answer, completed_seat, finding_head, supplies_no_vote};
use serde::Serialize;
use serde_json::Value;

/// One finding with the file and line it names.
#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub severity: String,
    pub path: String,
    pub line: u64,
    pub description: String,
}

/// What one answer line reports.
#[derive(Debug)]
pub enum Reported {
    Cited(Finding),
    /// A `FINDING:` line of HIGH or MED severity that names no file and line.
    Uncited,
}

impl Reported {
    /// HIGH and MED block. LOW is only recorded.
    pub fn blocks(&self) -> bool {
        !matches!(self, Self::Cited(finding) if finding.severity == "LOW")
    }
}

/// Whether the manifest pins this path in any scope, so a path with blanks can be told from prose.
pub fn listed_path(manifest: &ReviewManifest, path: &str) -> bool {
    manifest
        .parts
        .iter()
        .any(|part| part.paths.iter().any(|listed| listed == path))
}

/// Normalize the severity header without stripping punctuation from its actual payload.
fn finding_payload(line: &str) -> Option<(&str, &str, bool)> {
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

/// The line a citation starts at, from `8`, `8-12` or `8:5`.
fn cited_line(token: &str) -> Option<u64> {
    let token = token.trim_end_matches('`');
    let digits = token
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(token.len());
    let (line, rest) = token.split_at(digits);
    (rest.is_empty() || rest.starts_with(['-', ':', ',']))
        .then(|| line.parse().ok())
        .flatten()
}

/// Read one `path:line description` citation. Unmarked words with blanks are a path only when the
/// manifest or the caller knows them as one.
fn citation(
    severity: &str,
    payload: &str,
    explicit: bool,
    scoped: &impl Fn(&str) -> bool,
) -> Option<Finding> {
    let (path, line, description) = payload.match_indices(':').find_map(|(offset, _)| {
        let (number, description) = payload[offset + 1..].split_once(char::is_whitespace)?;
        let number = cited_line(number)?;
        let raw = &payload[..offset];
        let path = raw.trim_matches('`');
        if path.contains(char::is_whitespace) && !explicit && !raw.starts_with('`') && !scoped(path)
        {
            return None;
        }
        Some((path, number, description))
    })?;
    let description = description.trim();
    let description = description.strip_prefix("- ").unwrap_or(description);
    (line > 0 && !description.is_empty() && valid_diff_path(path)).then(|| Finding {
        severity: severity.into(),
        path: path.into(),
        line,
        description: description.into(),
    })
}

/// Read one answer line. Severity prose such as `HIGH: none` or `MED: N/A` reports nothing.
pub fn read_line(line: &str, scoped: &impl Fn(&str) -> bool) -> Option<Reported> {
    let (severity, payload, explicit) = finding_payload(line)?;
    if let Some(finding) = citation(severity, payload, explicit, scoped) {
        return Some(Reported::Cited(finding));
    }
    let nothing = payload
        .trim_end_matches(['.', ' ', '*', '_'])
        .to_ascii_lowercase();
    let empty = ["", "-", "none", "n/a", "no issues", "no findings"].contains(&nothing.as_str());
    (explicit && severity != "LOW" && !empty).then_some(Reported::Uncited)
}

/// Every finding of an answer outside quoted material.
pub fn reported<'a>(
    answer: &'a str,
    scoped: &'a impl Fn(&str) -> bool,
) -> impl Iterator<Item = Reported> + 'a {
    unquoted_lines(answer).filter_map(|line| read_line(line, scoped))
}

/// The effective decision of an answer: a HIGH or MED finding requests changes whatever the
/// verdict line says. A guard rejection stays one, and an answer without evidence has none.
pub fn answer_decision(
    record: &Value,
    answer: &str,
    scoped: &impl Fn(&str) -> bool,
) -> Option<AnswerDecision> {
    if supplies_no_vote(record, answer) {
        return None;
    }
    let decision = classify_answer(record, answer);
    if decision != Some(AnswerDecision::GuardFailure)
        && reported(answer, scoped).any(|finding| finding.blocks())
    {
        return Some(AnswerDecision::Review(SeatVerdict::RequestChanges));
    }
    decision
}

/// Only a successfully completed seat contributes a decision.
pub fn seat_decision(
    record: &Value,
    answer: &str,
    scoped: &impl Fn(&str) -> bool,
) -> Option<AnswerDecision> {
    completed_seat(record)
        .then(|| answer_decision(record, answer, scoped))
        .flatten()
}
