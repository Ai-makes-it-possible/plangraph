//! Render review output from the stored answer or the harness event stream.
use crate::review_split::{
    key_tail, normalize_head_tail, parse_verdict_text, unquoted_lines, SeatVerdict,
};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

/// A synthetic footer written when no review answer could be rendered.
pub const DIAGNOSTIC_REVIEW_TEXT: &str =
    "Full rendered review unavailable or unsupported.\nVERDICT: HALT\n";

/// Distinguish a reviewer's decision from a guard that blocked acceptance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerDecision {
    Review(SeatVerdict),
    GuardFailure,
}

impl AnswerDecision {
    /// Report the result without granting a guard rejection any review credit.
    pub fn verdict(self) -> SeatVerdict {
        match self {
            Self::Review(verdict) => verdict,
            Self::GuardFailure => SeatVerdict::Fail,
        }
    }
}

/// Identify diagnostic artifacts that carry only a synthesized verdict footer.
pub fn is_diagnostic_review(answer: &str) -> bool {
    let answer = answer.trim();
    answer == DIAGNOSTIC_REVIEW_TEXT.trim_end() || answer.starts_with("Agy review unavailable:")
}

/// Find the last verdict field outside examples while preserving its raw spelling.
pub fn last_verdict_line(answer: &str) -> Option<&str> {
    unquoted_lines(answer)
        .filter(|line| key_tail(line, "VERDICT").is_some())
        .last()
}

/// Recognize scope diagnostics outside findings and quoted material.
fn missing_scope(answer: &str) -> bool {
    unquoted_lines(answer)
        .map(scope_line_content)
        .take_while(|line| {
            !line.starts_with("finding:") && line.trim_end_matches(':').trim_end() != "findings"
        })
        .any(|line| scope_status(&line))
}

/// Remove Markdown list, heading and emphasis marks while keeping literal quote delimiters.
fn scope_line_content(line: &str) -> String {
    let line = line.trim();
    let (marker, body) = line.split_once(char::is_whitespace).unwrap_or(("", line));
    let ordered = marker.strip_suffix(['.', ')']).is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    });
    let content = if ordered || matches!(marker, "-" | "+" | "*") {
        body
    } else {
        line
    };
    content
        .replace(['*', '_'], "")
        .trim()
        .trim_start_matches('#')
        .trim_start()
        .to_ascii_lowercase()
}

/// Match a standalone scope diagnostic with an optional delimited reason.
fn scope_status(line: &str) -> bool {
    let statement = ["scope status:", "process no diff:"]
        .into_iter()
        .find_map(|label| line.strip_prefix(label))
        .unwrap_or(line)
        .trim_start();
    let statement = match statement.split_once(char::is_whitespace) {
        Some(("i" | "we", body)) => body.trim_start(),
        _ => statement,
    };
    [
        "could not read the diff",
        "couldn't read the diff",
        "could not access the diff",
        "no diff was provided",
        "diff was unavailable",
        "could not run any tools",
        "could not run tools",
        "all tool calls were refused",
        "could not see the diff",
    ]
    .into_iter()
    .any(|phrase| {
        statement.strip_prefix(phrase).is_some_and(|tail| {
            matches!(tail, "" | ".")
                || tail.starts_with(':')
                || tail.starts_with(" - ")
                || tail.starts_with(" — ")
                || tail.trim_start().starts_with('(')
        })
    })
}

/// Classify the review answer after applying scope and execution guards.
pub fn classify_answer(record: &Value, answer: &str) -> Option<AnswerDecision> {
    let no_review = ["verdict", "review_status", "status"].iter().any(|field| {
        record[field].as_str().is_some_and(|marker| {
            ["no_verdict", "noreview"]
                .iter()
                .any(|value| marker.eq_ignore_ascii_case(value))
        })
    });
    if no_review || is_diagnostic_review(answer) || missing_scope(answer) {
        return None;
    }
    let recorded = record["verdict"]
        .as_str()
        .unwrap_or("")
        .to_ascii_lowercase();
    Some(match (parse_verdict_text(answer)?, recorded.as_str()) {
        (SeatVerdict::Pass, "fail" | "halt") => AnswerDecision::GuardFailure,
        (SeatVerdict::Pass, "request_changes") => {
            AnswerDecision::Review(SeatVerdict::RequestChanges)
        }
        (verdict, _) => AnswerDecision::Review(verdict),
    })
}

/// Report the effective verdict of an answer without requiring a successful exit.
pub fn answer_verdict(record: &Value, answer: &str) -> Option<SeatVerdict> {
    classify_answer(record, answer).map(AnswerDecision::verdict)
}

/// Only a successfully completed seat may contribute a scoped review decision.
pub fn completed_seat_verdict(record: &Value, answer: &str) -> Option<AnswerDecision> {
    if !completed_seat(record) {
        return None;
    }
    classify_answer(record, answer)
}

/// Determine whether a seat exited successfully before looking up its answer.
pub fn completed_seat(record: &Value) -> bool {
    record["status"] == "completed" && record["exit_code"] == 0
}

/// Return material already saved by the runner. Diagnostic-only frames are not answer text.
pub fn record_answer(record: &Value) -> Option<String> {
    if let Some(answer) = record["rendered_review_answer"].as_str() {
        return Some(answer.to_owned());
    }
    let raw = record["stdout_tail"]
        .as_str()
        .filter(|s| !s.trim().is_empty())?;
    tail_answer(record, raw)
}

/// Render a stored tail with the harness that served the review.
fn tail_answer(record: &Value, raw: &str) -> Option<String> {
    let harness = &review_leg(record)["harness"];
    if harness == "muse" && raw.trim_start().starts_with('{') {
        return crate::muse::answer(raw);
    }
    if raw.trim_start().starts_with('{') {
        render_review(record, raw).or_else(|| extract_review_text_from_live_log(raw))
    } else if harness == "codex" {
        codex_terminal(raw).or_else(|| Some(raw.to_owned()))
    } else {
        Some(raw.to_owned())
    }
}

/// Read each answer copy independently, preserving unreadable copies for refusal.
pub fn record_answers(record: &Value) -> Vec<Option<String>> {
    let rendered = record
        .get("rendered_review_answer")
        .filter(|value| !value.is_null());
    rendered
        .into_iter()
        .map(|value| {
            value
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        })
        .chain(
            std::iter::once(record)
                .chain(serving_attempt(record))
                .map(|row| &row["stdout_tail"])
                .filter(|tail| !tail.is_null())
                .map(|tail| {
                    tail.as_str()
                        .filter(|s| !s.trim().is_empty())
                        .and_then(|raw| tail_answer(record, raw))
                }),
        )
        .collect()
}

/// The serving attempt follows any skipped or failed routing legs.
pub fn serving_attempt(record: &Value) -> Option<&Value> {
    record["attempts"]
        .as_array()?
        .iter()
        .rev()
        .find(|row| row.is_object() && row["status"] != "skipped")
}

/// Require every copy to agree on the answer, including evidence consumed by its callers.
pub fn consistent_record_answers<'a>(
    record: &Value,
    copies: &'a [Option<String>],
    head: &str,
    family: &str,
) -> Option<Vec<&'a str>> {
    use crate::changelog_docs::text_lines;

    let attempts = &record["attempts"];
    // Older single-attempt records still need their record-level answer.
    if record["rendered_review_answer"].is_null()
        && record["stdout_tail"].is_null()
        && !attempts.as_array().is_some_and(|rows| rows.len() > 1)
    {
        return None;
    }
    if (!attempts.is_null()
        && !attempts
            .as_array()
            .is_some_and(|rows| rows.iter().all(Value::is_object)))
        || serving_attempt(record).is_some_and(|row| {
            (!row["head_sha"].is_null() && row["head_sha"] != head)
                || (!row["served_family"].is_null() && row["served_family"] != family)
                || (!row["status"].is_null() && row["status"] != "completed")
                || (!row["served_model"].is_null()
                    && !record["served_model"].is_null()
                    && row["served_model"] != record["served_model"])
        })
    {
        return None;
    }
    let answers: Vec<_> = copies.iter().map(Option::as_deref).collect::<Option<_>>()?;
    let first = *answers.first()?;
    fn lines(answer: &str) -> impl Iterator<Item = &str> {
        text_lines(answer)
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
    }
    answers
        .iter()
        .all(|answer| {
            lines(first).eq(lines(answer))
                // The caller can report a missing verdict more precisely.
                && (unambiguous_verdict(answer).is_some()
                    || !unquoted_lines(answer).any(|line| key_tail(line, "VERDICT").is_some()))
                && unquoted_lines(answer).all(|line| {
                    key_tail(line, "HEAD").is_none_or(|tail| normalize_head_tail(tail) == head)
                        && ["FAMILY", "SERVED-FAMILY", "SERVED_FAMILY"]
                            .iter()
                            .all(|key| {
                                key_tail(line, key)
                                    .is_none_or(|tail| normalize_head_tail(tail) == family)
                            })
                })
        })
        .then_some(answers)
}

/// Every verdict declaration in a corroborating answer must state the same decision.
fn unambiguous_verdict(answer: &str) -> Option<SeatVerdict> {
    let verdict = answer_verdict(&Value::Null, answer)?;
    unquoted_lines(answer)
        .filter(|line| key_tail(line, "VERDICT").is_some())
        .all(|line| parse_verdict_text(line) == Some(verdict))
        .then_some(verdict)
}

/// The leg selected for the completed run and the harness that rendered its answer.
pub fn review_leg(record: &Value) -> &Value {
    record
        .get("chosen_leg")
        .filter(|leg| leg.is_object())
        .or_else(|| {
            record["attempts"]
                .as_array()
                .and_then(|attempts| attempts.last())
                .map(|attempt| &attempt["leg"])
        })
        .unwrap_or(&Value::Null)
}

/// Render the archived log according to the completed run's actual harness.
pub fn render_review(record: &Value, log: &str) -> Option<String> {
    match review_leg(record)["harness"].as_str() {
        Some("codex") => codex_json(log).or_else(|| codex_terminal(log)),
        Some("muse") => crate::muse::answer(log),
        harness => extract(log, harness),
    }
}

fn codex_json(log: &str) -> Option<String> {
    let mut answer = None;
    let mut completed = None;
    for line in log.lines().filter(|line| !line.trim().is_empty()) {
        let event: Value = serde_json::from_str(line).ok()?;
        match event["type"].as_str() {
            Some("turn.started" | "turn.failed") => {
                answer = None;
                completed = None;
            }
            Some("item.completed") if event["item"]["type"] == "agent_message" => {
                answer = event["item"]["text"].as_str().map(str::to_owned);
            }
            Some("turn.completed") => completed = answer.take(),
            _ => {}
        }
    }
    completed
}

fn codex_terminal(log: &str) -> Option<String> {
    let lines: Vec<&str> = log.lines().collect();
    for (header, pair) in lines.windows(2).enumerate().rev() {
        let n = pair[1].trim();
        if pair[0].trim() != "tokens used"
            || n.is_empty()
            || !n.bytes().all(|byte| byte.is_ascii_digit() || byte == b',')
            || !n.bytes().any(|byte| byte.is_ascii_digit())
        {
            continue;
        }
        // Codex prints the final answer again after usage. The earlier copy has a `codex` boundary.
        let boundary = lines[..header]
            .iter()
            .rposition(|line| line.trim() == "codex")?;
        let rendered = lines[header + 2..].join("\n");
        let answer = if rendered.trim().is_empty() {
            lines[boundary + 1..header].join("\n")
        } else {
            rendered
        };
        return (!answer.trim().is_empty()).then_some(answer);
    }
    None
}

/// Extract rendered review answer text from claude, agy, or opencode `live.log` NDJSON.
pub fn extract_review_text_from_live_log(live_log: &str) -> Option<String> {
    crate::muse::answer(live_log).or_else(|| extract(live_log, None))
}

/// Render the answer, allowing known archival damage only for the identified harness.
fn extract(live_log: &str, harness: Option<&str>) -> Option<String> {
    let mut result: Option<String> = None;
    let mut oc_event_log = false;
    let mut oc_texts: Vec<String> = Vec::new();
    let mut delta_id: Option<String> = None;
    let mut previous_was_anonymous = false;
    let mut oc_completed: Option<String> = None;
    let mut oc_stopped = false;

    for line in live_log.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(frame) = serde_json::from_str::<Value>(line) else {
            // Some saved AGY progress text has invalid escapes. A broken terminal frame is
            // still an unreadable review, even if an earlier result succeeded.
            let line = line.trim();
            if harness == Some("agy") && line.starts_with(r#"{"event":"step_update""#) {
                continue;
            }
            // The live-log scrubber can withhold a long line or break a tool frame's JSON.
            // A later answer can recover, but an answer before the gap cannot count.
            if harness == Some("opencode")
                && (line == "[autoos:overlong line withheld]"
                    || line.starts_with(r#"{"type":"tool_use","#))
            {
                result = None;
                oc_texts.clear();
                delta_id = None;
                previous_was_anonymous = false;
                oc_completed = None;
                oc_stopped = false;
                continue;
            }
            return None;
        };
        let prior_was_anonymous = std::mem::take(&mut previous_was_anonymous);
        if frame["event"] == "result" {
            result = if frame["result"]["status"] == "SUCCESS" {
                frame["result"]["response"].as_str().map(str::to_owned)
            } else {
                None
            };
        } else if frame["type"] == "result" {
            result = successful_claude_result(&frame).map(str::to_owned);
        } else if let (Some(kind), Some(part)) = (
            frame["type"].as_str(),
            frame.get("part").and_then(Value::as_object),
        ) {
            match kind {
                "step_start" => {
                    oc_event_log = true;
                    oc_texts.clear();
                    delta_id = None;
                    if !oc_stopped {
                        oc_completed = None;
                    }
                }
                "text" | "text-delta" | "text_delta" => {
                    if let Some(text) = part.get("text").and_then(Value::as_str) {
                        oc_texts.push(text.to_owned());
                        delta_id = None;
                        if !text.trim().is_empty() {
                            oc_completed = None;
                        }
                    } else if let Some(delta) = part.get("delta").and_then(Value::as_str) {
                        let id = part.get("id").and_then(Value::as_str);
                        let continues_part =
                            id.map_or(prior_was_anonymous, |id| delta_id.as_deref() == Some(id));
                        match oc_texts.last_mut() {
                            Some(text) if continues_part => text.push_str(delta),
                            _ => oc_texts.push(delta.to_owned()),
                        }
                        delta_id = id.map(str::to_owned);
                        previous_was_anonymous = id.is_none();
                        oc_completed = None;
                    }
                }
                "tool_use" => {
                    oc_completed = None;
                }
                "step_finish" => {
                    oc_event_log = true;
                    oc_stopped = part.get("reason").and_then(Value::as_str) == Some("stop");
                    if oc_stopped {
                        if oc_texts.iter().any(|t| !t.trim().is_empty()) {
                            oc_completed = Some(oc_texts.join("\n"));
                        }
                    } else {
                        oc_completed = Some(oc_texts.join("\n"));
                    }
                }
                _ => {}
            }
        }
    }

    if let Some(text) = result {
        return Some(text);
    }
    if oc_event_log {
        return oc_completed.filter(|t| !t.trim().is_empty());
    }
    None
}

#[cfg(test)]
#[path = "review_text_tests.rs"]
mod tests;

/// Whether a witnessed identity is nonempty and is not an unavailable placeholder.
pub fn known_identity(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && !["unknown", "unsure", "unwitnessed", "null"]
            .iter()
            .any(|placeholder| value.eq_ignore_ascii_case(placeholder))
}

/// The model served by the direct Claude review seat.
pub const DIRECT_SONNET_MODEL: &str = "claude-sonnet-5-6";
/// Match supported Sonnet review witnesses, including saved 5.5 votes and effort variants.
pub fn sonnet_review_model(model: &str) -> bool {
    ["claude-sonnet-5-5", DIRECT_SONNET_MODEL]
        .into_iter()
        .any(|name| {
            model
                .strip_prefix(name)
                .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('-'))
        })
}

/// The identity a field states, trimmed; `None` when it is absent or a placeholder.
pub fn stated_identity(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| known_identity(value))
}

/// Extract the answer from a successful Claude result frame with a string payload.
pub fn successful_claude_result(frame: &Value) -> Option<&str> {
    (frame["type"] == "result"
        && frame["is_error"] == false
        && (frame["subtype"].is_null() || frame["subtype"] == "success"))
        .then(|| frame["result"].as_str())
        .flatten()
}

/// Return the leading finding token and payload, skipping empty severity tallies.
pub fn finding_head(line: &str) -> Option<(&str, &str)> {
    fn lead(s: &str) -> &str {
        s.trim_start_matches(|c: char| c.is_whitespace() || "#-*_[(".contains(c))
    }
    let mut rest = lead(line);
    let digits = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    if digits.len() < rest.len() {
        rest = lead(digits.strip_prefix(['.', ')'])?);
    }
    rest = lead(rest.strip_prefix("FINDING:").unwrap_or(rest));
    if let Some(tail) = rest.strip_prefix("NEW-REQ") {
        if !tail.starts_with(char::is_alphanumeric) {
            return Some(("NEW-REQ", tail));
        }
    }
    let end = rest
        .find(|c: char| !c.is_alphanumeric())
        .unwrap_or(rest.len());
    let (severity, tail) = rest.split_at(end);
    if matches!(severity, "HIGH" | "MED" | "LOW") && NO_FINDING.is_match(rest) {
        return None;
    }
    Some((severity, tail))
}

static HIGH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bHIGH\b").unwrap());
/// What stands right before a `HIGH` that says there is none.
static NONE_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:^|[^A-Za-z0-9_.])(?:0|zero|without|not",
        r"|no(?: (?:new|open|remaining|unresolved|other|further))?",
        r"|(?:no findings?|none|nothing)(?: (?:of|at|rated|rated at))?)",
        r"(?: a| any)?[\s`*_(]*$",
    ))
    .unwrap()
});
/// What stands right after it: `HIGH: none`, `HIGH/MED: 0`, `HIGH-free`.
static NONE_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^[`*_]*(?:-free\b|(?:[-/][A-Za-z]+)*(?: (?:findings?|severity|issues?|count))*",
        r"[\s:=|*_`]*(?:(?:none|zero|n/a)\b|0(?:[\s,;|)\]*_`]|\.(?:\s|$)|$)",
        r"|no(?: findings?)?\s*(?:[.,;|)]|$)))",
    ))
    .unwrap()
});

/// A finding line that only says there is none: `HIGH: none`, `MED findings: 0`, `HIGH-free`, a
/// tally. Anything else after the word makes it a finding, as in `HIGH: none of the callers`.
static NO_FINDING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^(?:HIGH|MED|LOW)[`*_]*(?:-free\b|(?:[-/][A-Za-z]+)*",
        r"(?: (?:findings?|severity|issues?|count))*[\s:=|*_`]*",
        r"(?:none|zero|n/a|0|no(?: (?:findings?|issues?))?)(?: (?:findings?|found))?)",
        r"[\s`*_)\]]*(?:$|[.;](?:\s|$)|(?:[,|/]\s*)?(?:HIGH|MED|LOW|NIT)s?\b)",
    ))
    .unwrap()
});

/// A count of findings right after the word: nothing before it takes that back.
static COUNTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[`*_]*[\s:=|]+[1-9]").unwrap());

/// Count lines that name a HIGH finding, including ones in prose or a table.
pub fn high_findings(answer: &str) -> u64 {
    unquoted_lines(answer)
        .filter(|line| {
            let explicit =
                finding_head(line).is_some_and(|(level, _)| matches!(level, "HIGH" | "P1"));
            explicit
                || HIGH.find_iter(line).any(|word| {
                    let (before, after) = (&line[..word.start()], &line[word.end()..]);
                    COUNTED.is_match(after)
                        || !NONE_BEFORE.is_match(before) && !NONE_AFTER.is_match(after)
                })
        })
        .count() as u64
}

/// Whether an answer contains at least one HIGH finding outside quoted material.
pub fn names_high(answer: &str) -> bool {
    high_findings(answer) != 0
}
