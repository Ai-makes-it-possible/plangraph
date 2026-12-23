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

/// The text after a leading `FINDING` word, in a plain, list or emphasised line.
fn marked_text(line: &str) -> Option<&str> {
    let lead = |text: &'_ str| -> usize {
        text.len()
            - text
                .trim_start_matches(|c: char| c.is_whitespace() || "#-*_[(".contains(c))
                .len()
    };
    let text = &line[lead(line)..];
    let digits = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let text = match digits.strip_prefix(['.', ')']) {
        Some(item) if digits.len() < text.len() => &item[lead(item)..],
        _ => text,
    };
    let tail = text.strip_prefix("FINDING")?;
    (!tail.starts_with(char::is_alphanumeric)).then(|| {
        tail.trim_start_matches(|c: char| {
            c.is_whitespace() || ":*_])".contains(c) || DASHES.contains(&c)
        })
    })
}

/// The severity of a line, its text without decoration, and whether `FINDING` marks it. A marked
/// line without a known severity counts as MED.
fn finding_payload(line: &str) -> Option<(&'static str, &str, bool)> {
    let marked = marked_text(line);
    let head = finding_head(marked.unwrap_or(line));
    let severity = head.and_then(|(word, _)| match word {
        "HIGH" => Some("HIGH"),
        "MED" => Some("MED"),
        "LOW" => Some("LOW"),
        _ => None,
    });
    let (Some(severity), Some((word, payload))) = (severity, head) else {
        let other = head.is_some_and(|(word, _)| matches!(word, "NEW-REQ" | "PROCESS"));
        return marked.filter(|_| !other).map(|text| ("MED", text, true));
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
    Some((severity, payload, marked.is_some()))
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

/// A sentence with a colon that names a place in passing, as `priority note: see a.rs:8 here`.
/// Words stand before the path and the text runs on after the line number without punctuation.
fn prose(payload: &str, at: usize, number: usize) -> bool {
    let Some((_, words)) = payload[..at].rsplit_once(": ") else {
        return false;
    };
    let end = payload[number..]
        .find(char::is_whitespace)
        .map_or(payload.len(), |length| number + length);
    let rest = payload[end..].trim_start();
    words
        .split('/')
        .next()
        .is_some_and(|first| first.contains(char::is_whitespace))
        && !payload[..end].ends_with([':', ','])
        && !rest.is_empty()
        && !rest.starts_with(DASHES)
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

/// Read one `path:line description` citation. The path is kept as written, known or not.
fn citation(severity: &str, payload: &str) -> Option<Finding> {
    let (before, line, description) = payload.match_indices(':').find_map(|(offset, _)| {
        let (number, description) = payload[offset + 1..].split_once(char::is_whitespace)?;
        Some((&payload[..offset], cited_line(number)?, description))
    })?;
    // A label such as `Correctness: ` is no part of the path.
    let path = before.rsplit_once(": ").map_or(before, |(_, path)| path);
    let path = path.trim().trim_matches('`');
    let description = description.trim();
    let description = description.strip_prefix("- ").unwrap_or(description);
    (line > 0 && !description.is_empty() && valid_diff_path(path)).then(|| Finding {
        severity: severity.into(),
        path: path.into(),
        line,
        description: description.into(),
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
    if !marked && line_reference(payload).is_none_or(|(at, number)| prose(payload, at, number)) {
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
