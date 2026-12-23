//! Read one seat answer: the findings it cites and the verdict they leave it with. The join, the
//! stored receipt, the Keeper attribution and the pull request page all read answers here.
use crate::review_split::{unquoted_lines, valid_diff_path, SeatVerdict};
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
    /// Last cited line; `line` when the citation names one line.
    #[serde(skip)]
    pub end: u64,
    /// Longer readings of the cited path, when a `: ` stands before `path`.
    #[serde(skip)]
    pub also: Vec<String>,
}

/// What one answer line reports.
#[derive(Debug)]
pub enum Reported {
    Cited(Finding),
    /// A HIGH or MED finding without a readable file and line, with its severity.
    Uncited(&'static str),
}

impl Reported {
    pub fn severity(&self) -> &str {
        match self {
            Self::Cited(finding) => &finding.severity,
            Self::Uncited(severity) => severity,
        }
    }

    /// HIGH and MED block. LOW is only recorded.
    pub fn blocks(&self) -> bool {
        self.severity() != "LOW"
    }
}

const DASHES: [char; 4] = ['-', '\u{2013}', '\u{2014}', '|'];

/// The severity of a line, its text without decoration, and whether `FINDING` marks it. A marked
/// line without a known severity counts as MED.
fn finding_payload(line: &str) -> Option<(&'static str, &str, bool)> {
    let (mut word, mut payload) = finding_head(line)?;
    let mut text = &line[line.len() - payload.len() - word.len()..];
    let mut marked = line[..line.len() - text.len()].contains("FINDING");
    if word == "FINDING" {
        // `finding_head` takes `FINDING:` itself; other markers end here.
        text = payload.trim_start_matches(|c: char| {
            c.is_whitespace() || ":*_])".contains(c) || DASHES.contains(&c)
        });
        marked = true;
        (word, payload) = finding_head(text).unwrap_or(("", text));
    }
    let severity = match word {
        "HIGH" => "HIGH",
        "MED" => "MED",
        "LOW" => "LOW",
        "NEW-REQ" | "PROCESS" => return None,
        _ => return marked.then_some(("MED", text, true)),
    };
    let before = &line[..line.len() - payload.len() - word.len()];
    let payload = payload.strip_prefix(':').unwrap_or(payload);
    let payload = [
        ("**", "**"),
        ("__", "__"),
        ("*", "*"),
        ("_", "_"),
        ("[", "]"),
        ("(", ")"),
    ]
    .into_iter()
    .find(|(open, _)| before.ends_with(open))
    .and_then(|(_, close)| payload.strip_prefix(close))
    .unwrap_or(payload);
    let payload = payload.strip_prefix(':').unwrap_or(payload).trim_start();
    let payload = match payload.strip_prefix(DASHES) {
        Some(rest) if rest.starts_with(char::is_whitespace) => rest.trim_start(),
        _ => payload,
    };
    Some((severity, payload, marked))
}

/// Where a text first names a line, as `path:8`, `#L8` or `line 8`: the offsets of the marker and
/// of the number.
fn line_reference(text: &str) -> Option<(usize, usize)> {
    let text = text.to_ascii_lowercase();
    [":", "#l", "line ", "lines "]
        .into_iter()
        .filter_map(|marker| {
            text.match_indices(marker).find_map(|(at, _)| {
                let number = at + marker.len();
                let inside_word = marker.starts_with("line")
                    && text[..at].ends_with(|c: char| c.is_alphanumeric());
                (!inside_word && text[number..].starts_with(|c: char| c.is_ascii_digit()))
                    .then_some((at, number))
            })
        })
        .min()
}

/// A note that only points at a place, as `priority note: see a.rs:8`: a label of several words,
/// then `see`.
fn prose(payload: &str, at: usize) -> bool {
    payload[..at]
        .rsplit_once(": ")
        .is_some_and(|(label, words)| {
            label.trim().contains(char::is_whitespace)
                && words.trim_start().to_ascii_lowercase().starts_with("see ")
        })
}

/// The first and last line of a citation, from `8`, `8-12` or `8:5`.
fn cited_lines(token: &str) -> Option<(u64, u64)> {
    let token = token.trim_end_matches('`');
    let digits = token
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(token.len());
    let (line, rest) = token.split_at(digits);
    if !(rest.is_empty() || rest.starts_with(['-', ':', ','])) {
        return None;
    }
    let line = line.parse().ok()?;
    let end = rest.strip_prefix('-').and_then(|end| {
        let digits = end.split(|c: char| !c.is_ascii_digit()).next()?;
        digits.parse().ok()
    });
    Some((line, end.unwrap_or(line)))
}

/// Read one `path:line description` citation. A colon may belong to the path or end a label, so the
/// text after each `: ` is a reading too: the shortest is `path`, the others are `also`.
fn citation(severity: &str, payload: &str) -> Option<Finding> {
    let (before, (line, end), description) =
        payload.match_indices(':').find_map(|(offset, _)| {
            let (number, description) = payload[offset + 1..].split_once(char::is_whitespace)?;
            Some((&payload[..offset], cited_lines(number)?, description))
        })?;
    let mut readings: Vec<String> = std::iter::once(0)
        .chain(before.match_indices(": ").map(|(at, _)| at + 2))
        .map(|start| before[start..].trim().trim_matches('`'))
        .filter(|path| valid_diff_path(path))
        .map(str::to_owned)
        .collect();
    let path = readings.pop()?;
    let description = description.trim();
    let description = description.strip_prefix("- ").unwrap_or(description);
    (line > 0 && !description.is_empty()).then(|| Finding {
        severity: severity.into(),
        path,
        line,
        description: description.into(),
        end,
        also: readings,
    })
}

/// Read one answer line. A `FINDING` line counts, and so does a severity followed by a line number.
/// Severity prose such as `HIGH: none` or `MED: N/A` reports nothing.
pub fn read_line(line: &str) -> Option<Reported> {
    let (severity, payload, marked) = finding_payload(line)?;
    let nothing = payload
        .trim_end_matches(['.', ' ', '*', '_'])
        .to_ascii_lowercase();
    if ["", "-", "none", "n/a", "no issues", "no findings"].contains(&nothing.as_str()) {
        return None;
    }
    if !marked && line_reference(payload).is_none_or(|(at, _)| prose(payload, at)) {
        return None;
    }
    if let Some(finding) = citation(severity, payload) {
        return Some(Reported::Cited(finding));
    }
    (severity != "LOW").then_some(Reported::Uncited(severity))
}

/// Every finding of an answer outside quoted material.
pub fn reported(answer: &str) -> impl Iterator<Item = Reported> + '_ {
    unquoted_lines(answer).filter_map(read_line)
}

/// The effective decision of an answer: a HIGH or MED finding requests changes whatever the
/// verdict line says. A guard rejection stays one, and an answer without evidence has none.
pub fn answer_decision(record: &Value, answer: &str) -> Option<AnswerDecision> {
    if supplies_no_vote(record, answer) {
        return None;
    }
    let decision = classify_answer(record, answer);
    if decision != Some(AnswerDecision::GuardFailure)
        && reported(answer).any(|finding| finding.blocks())
    {
        return Some(AnswerDecision::Review(SeatVerdict::RequestChanges));
    }
    decision
}

/// Only a successfully completed seat contributes a decision.
pub fn seat_decision(record: &Value, answer: &str) -> Option<AnswerDecision> {
    completed_seat(record)
        .then(|| answer_decision(record, answer))
        .flatten()
}
