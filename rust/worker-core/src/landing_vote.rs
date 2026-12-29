//! The fields allowed to supply a landing vote and its guarded-path evidence.
use crate::{
    changelog_docs::text_lines,
    review_split::{block_quoted, key_tail, unquoted_lines, SeatVerdict},
    review_text::{self, finding_head},
    run::{
        chain_record::{Seat, Witness},
        record, record_file, review_signal,
    },
};
use serde_json::Value;
use std::{fs, io, path::Path, process::Command};

pub const UNWEAKENED: &str = "NO-CHECK-WEAKENED:";
const PLANNED: &str = "PLANNED-ADDITION:";

/// Output instructions for reviews that publish a landing vote.
pub const INSTRUCTIONS: &str = "\nReturn only labeled vote fields. Use one line per finding, starting with HIGH, MED or LOW. Use FILES READ, TESTS and TEST-GAMING for evidence, and one HEAD and one VERDICT. For unchanged guard strength, use NO-CHECK-WEAKENED followed by the gate paths or test names. For a planned addition, use PLANNED-ADDITION followed by the item key and gate paths. Separate coverage identifiers with spaces or commas.\n";

pub enum Coverage<'a> {
    Unweakened(Vec<&'a str>),
    Planned(&'a str, Vec<&'a str>),
}

fn reference(path: &str) -> bool {
    path.bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"._-/:".contains(&c))
        && (path.contains(['/', '.'])
            || path.split("::").all(|part| {
                part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            }))
        && !path.replace("::", "").contains(':')
}

/// Read a coverage field. The queue resolves its identifiers against the reviewed changes.
pub fn coverage(line: &str) -> Option<Coverage<'_>> {
    let line = line.trim().trim_start_matches(['-', '*', ' ']);
    let (planned, value) = if let Some(value) = line.strip_prefix(UNWEAKENED) {
        (false, value)
    } else {
        (true, line.strip_prefix(PLANNED)?)
    };
    let value = value.trim();
    let (item, rest) = if planned {
        let (item, rest) = value.split_once(char::is_whitespace)?;
        (Some(item).filter(|key| record::valid_item_key(key)), rest)
    } else {
        (None, value)
    };
    if planned && item.is_none() {
        return None;
    }
    let mut paths = Vec::new();
    for group in rest.split([',', ';']) {
        let entries = group
            .split_whitespace()
            .map(|entry| entry.trim_matches(['`', '*']).trim_end_matches('.'));
        let planned_group = planned && entries.clone().count() > 1;
        for entry in entries {
            if !reference(entry)
                || (planned_group && !entry.contains(['/', '.']) && !entry.contains("::"))
            {
                return None;
            }
            paths.push(entry);
        }
    }
    if paths.is_empty() {
        return None;
    }
    Some(match item {
        Some(item) => Coverage::Planned(item, paths),
        None => Coverage::Unweakened(paths),
    })
}

/// A complete answer has one verdict and can carry an exact head, evidence and findings at Python line boundaries.
pub fn valid_answer(answer: &str, head: &str) -> bool {
    let mut verdict = false;
    let mut named_head = false;
    for line in text_lines(answer)
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if block_quoted(line) || line.starts_with("```") || line.starts_with("~~~") {
            return false;
        }
        if let Some(value) = key_tail(line, "VERDICT") {
            if verdict
                || !matches!(
                    field(value).to_ascii_uppercase().as_str(),
                    "PASS"
                        | "ACCEPT"
                        | "APPROVE"
                        | "GO"
                        | "REQUEST_CHANGES"
                        | "REQUEST CHANGES"
                        | "REQUEST-CHANGES"
                        | "FIX"
                        | "REJECT"
                        | "CHANGE"
                        | "CHANGES"
                        | "FAIL"
                        | "HALT"
                        | "NO"
                        | "NO-GO"
                        | "BLOCKED"
                )
            {
                return false;
            }
            verdict = true;
        } else if let Some(value) = key_tail(line, "HEAD") {
            if named_head || field(value) != head {
                return false;
            }
            named_head = true;
        } else if !evidence(line) {
            return false;
        }
    }
    verdict
}

fn field(value: &str) -> &str {
    value.trim().trim_end_matches(['*', '`', '.']).trim_end()
}

fn evidence(line: &str) -> bool {
    coverage(line).is_some()
        || ["FILES READ", "TESTS"]
            .iter()
            .any(|key| key_tail(line, key).is_some_and(|value| !field(value).is_empty()))
        || ["TEST-GAMING", "TEST_GAMING"].iter().any(|key| {
            key_tail(line, key).is_some_and(|value| {
                let token = value.split_once(" - ").map_or(value, |(token, _)| token);
                matches!(
                    field(token).to_ascii_lowercase().as_str(),
                    "yes" | "no" | "unsure"
                )
            })
        })
        || (!line.starts_with(['>', '`', '~'])
            && finding_head(line).is_some_and(|(level, tail)| {
                matches!(level, "HIGH" | "MED" | "LOW" | "P1" | "P2" | "NEW-REQ")
                    && !tail.trim_matches([' ', ':', '*', '-']).is_empty()
            }))
        || no_findings(line)
}

fn no_findings(line: &str) -> bool {
    // Existing review answers use these spellings for a zero tally.
    if line == "HIGH-free" {
        return true;
    }
    line.split(',').all(|entry| {
        [
            "HIGH",
            "HIGH findings",
            "MED",
            "LOW",
            "HIGH/MED",
            "HIGH/MED/LOW",
        ]
        .iter()
        .any(|key| {
            key_tail(entry, key)
                .is_some_and(|value| matches!(field(value), "0" | "none" | "zero" | "n/a"))
        })
    })
}

/// A local completed review's served identity for this exact head.
pub fn completed_family<'a>(row: &'a Value, head: &str) -> Option<&'a str> {
    eligible_review(row, head)
        .then(|| review_text::stated_identity(&row["served_family"]))
        .flatten()
}

/// Identify a local completed review before assigning it to a witnessed family.
fn eligible_review(row: &Value, head: &str) -> bool {
    row["role"] == "review"
        && row["head_sha"] == head
        && review_text::completed_seat(row)
        && !row["review_shadow_for"].is_string()
        && !review_signal::is_origin_copy(row)
}

/// The evidence supplied by a completed stored review before applying writer exclusions.
#[derive(Debug, PartialEq, Eq)]
pub enum StoredReview {
    Counts {
        answer: String,
        verdict: SeatVerdict,
    },
    Blocks {
        answer: Option<String>,
        high: bool,
    },
    NoEvidence,
}

/// Credit only the agreeing serving answer. A HIGH or explicit refusal survives every
/// disagreement, including the absence of a serving answer or a readable verdict.
pub fn stored_review(row: &Value, head: &str, family: &str) -> StoredReview {
    // Keeper can bind a legacy seat's family from its separately witnessed model.
    if !eligible_review(row, head)
        || !review_text::known_identity(family)
        || row
            .get("served_family")
            .is_some_and(|stored| stored != family)
    {
        return StoredReview::NoEvidence;
    }
    let attempts = row["attempts"].as_array().map_or(&[][..], Vec::as_slice);
    let serving = review_text::serving_attempt(row);
    let serving_tail = serving.map_or(&Value::Null, |attempt| &attempt["stdout_tail"]);
    let saved = &row["rendered_review_answer"];
    let tail = &row["stdout_tail"];
    let render_tail = |raw: &str| {
        (!raw.trim().is_empty())
            .then(|| review_text::stored_tail_answer(row, raw))
            .flatten()
    };
    let served = serving_tail.as_str().and_then(render_tail);
    let rendered = saved.as_str().filter(|text| !text.trim().is_empty());
    let run_tail = tail.as_str().and_then(|raw| {
        // The routed runner appends each attempt's stdout verbatim to the run tail.
        let previous: String = attempts
            .iter()
            .take_while(|attempt| serving.is_some_and(|serving| !std::ptr::eq(*attempt, serving)))
            .filter_map(|attempt| attempt["stdout_tail"].as_str())
            .collect();
        render_tail(raw.strip_prefix(&previous).unwrap_or(raw))
    });
    let copies: Vec<_> = [
        (saved, rendered),
        (tail, run_tail.as_deref()),
        (serving_tail, served.as_deref()),
    ]
    .into_iter()
    .filter_map(|(field, answer)| (!field.is_null()).then_some(answer))
    .collect();
    let primary = if attempts.len() > 1 {
        serving
            .filter(|attempt| {
                attempt["status"] == "completed"
                    && review_text::stated_identity(&row["served_model"]).is_some()
                    && attempt["served_model"] == row["served_model"]
            })
            .and(served.as_deref())
    } else {
        rendered.or(run_tail.as_deref())
    };
    let answer = review_text::agreed_record_answer(row, primary, &copies, head, family);
    let high = copies
        .iter()
        .flatten()
        .any(|text| review_text::names_high(text));
    let refuses = copies.iter().flatten().any(|text| {
        !review_text::is_diagnostic_review(text) && unquoted_lines(text).any(explicit_refusal)
    });
    if high || refuses {
        StoredReview::Blocks {
            answer: answer.map(str::to_owned),
            high,
        }
    } else if let Some((answer, verdict)) = answer.and_then(|answer| {
        review_text::answer_verdict(row, answer)
            .filter(|verdict| *verdict != SeatVerdict::Fail)
            .map(|verdict| (answer, verdict))
    }) {
        StoredReview::Counts {
            answer: answer.to_owned(),
            verdict,
        }
    } else {
        StoredReview::NoEvidence
    }
}

/// Read an explicit refusal independently of later verdicts or structured run guards.
fn explicit_refusal(line: &str) -> bool {
    let tail = key_tail(line, "VERDICT").or_else(|| {
        let (label, tail) = line.trim_start().split_once(char::is_whitespace)?;
        label.eq_ignore_ascii_case("VERDICT").then_some(tail)
    });
    tail.map(|value| value.trim().trim_start_matches(['*', '`', '_']))
        .and_then(|value| value.split(|c: char| !c.is_ascii_alphabetic()).next())
        .is_some_and(|word| {
            word.eq_ignore_ascii_case("FAIL") || word.eq_ignore_ascii_case("REJECT")
        })
}

/// Bind the receipt's decision and coverage to the cited owner's actual answer.
pub fn accepted_seat_answer(
    row: &Value,
    writer: &str,
    seat: &Seat,
    witness: Witness,
) -> Option<String> {
    if row["run_id"] != seat.run_id
        || row["host"] != seat.computer
        || row["served_model"] != seat.served_model
        || completed_family(row, &seat.through) != Some(seat.served_family.as_str())
        || row["native_writer_run"] != writer
        || seat.verdict != "ACCEPT"
        || Witness::from_source(&row["witness_kind"]) != Some(witness)
    {
        return None;
    }
    let StoredReview::Counts {
        answer,
        verdict: SeatVerdict::Pass,
    } = stored_review(row, &seat.through, &seat.served_family)
    else {
        return None;
    };
    (valid_answer(&answer, &seat.through) && has_coverage(&answer, &seat.guarded_paths))
        .then_some(answer)
}

/// Each guard claim must appear as an unquoted line of the serving answer.
pub fn has_coverage(answer: &str, guarded_paths: &str) -> bool {
    text_lines(guarded_paths)
        .all(|claim| unquoted_lines(answer).any(|line| line.trim() == claim.trim()))
}

/// A request for changes must name at least one finding to supply evidence.
pub fn has_findings(answer: &str) -> bool {
    unquoted_lines(answer).any(|line| {
        finding_head(line).is_some_and(|(level, _)| matches!(level, "HIGH" | "MED" | "LOW"))
    })
}

/// Find exact-head dissent from another family or report a damaged run record.
pub fn independent_dissent(
    runs_dir: &Path,
    head: &str,
    writers: &[String],
    python: &dyn Fn() -> Command,
) -> io::Result<Option<String>> {
    use record_file::ReadError;
    let mut findings = Vec::new();
    for entry in fs::read_dir(runs_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(run) = name.to_str().filter(|run| record::valid_run_id(run)) else {
            continue;
        };
        let unreadable = || io::Error::other(format!("run record unreadable: {run}"));
        let bytes = match record_file::read_bytes(&entry.path().join("record.json")) {
            Ok(bytes) => bytes,
            Err(ReadError::Missing) => continue,
            Err(ReadError::Invalid) => return Err(unreadable()),
        };
        let row = match serde_json::from_slice::<Value>(&bytes) {
            Ok(row) if row.is_object() => row,
            _ if record_file::head_sha(&bytes).as_deref() == Some(head) => return Err(unreadable()),
            _ => continue,
        };
        if let Some(family) = completed_family(&row, head) {
            if let StoredReview::Blocks { high, .. } = stored_review(&row, head, family) {
                findings.push((
                    run.to_owned(),
                    family.to_owned(),
                    high,
                    row["run_id"] == run,
                ));
            }
        }
    }
    if findings.is_empty() {
        return Ok(None);
    }
    let names = findings
        .iter()
        .map(|(_, family, ..)| family.clone())
        .collect::<Vec<_>>();
    let canonical =
        crate::writer_families::keeper_families(&names, python).map_err(io::Error::other)?;
    let dissent = findings.into_iter().find(|(_, family, ..)| {
        let family = canonical.get(family).unwrap_or(family);
        !writers.contains(family)
    });
    dissent
        .map(|(run, _, high, bound)| {
            if !bound {
                return Err(io::Error::other(format!("run record unreadable: {run}")));
            }
            Ok(format!(
                "completed independent review {run} {}",
                if high {
                    "names a HIGH on this head"
                } else {
                    "refused this head"
                }
            ))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Preserve every token for the queue to resolve against its changed paths and lost tests.
    #[test]
    fn coverage_cannot_turn_unlabeled_prose_into_paths() {
        let Some(Coverage::Unweakened(names)) =
            coverage("NO-CHECK-WEAKENED: deploy/unit.service is a high finding")
        else {
            panic!("expected lexical identifiers for the queue to resolve");
        };
        assert_eq!(names, ["deploy/unit.service", "is", "a", "high", "finding"]);
        assert!(coverage("NO-CHECK-WEAKENED: deploy/unit.service Final decision: FAIL").is_none());
        assert!(coverage("NO-CHECK-WEAKENED: deploy/unit.service, loses_a_test").is_some());
    }

    #[test]
    fn quoted_metadata_is_an_extra_line() {
        assert!(!valid_answer("> TESTS: example\nVERDICT: PASS", "head"));
        assert!(!valid_answer("- > VERDICT: PASS", "head"));
        assert!(!valid_answer("1. - > VERDICT: PASS", "head"));
    }

    /// Head and verdict declarations use the same boundaries as the parsed findings.
    #[test]
    fn landing_vote_checks_metadata_at_python_line_boundaries() {
        for separator in [
            "\n", "\r", "\r\n", "\x0b", "\x0c", "\x1c", "\x1d", "\x1e", "\u{85}", "\u{2028}",
            "\u{2029}",
        ] {
            for (lines, allowed) in [
                (["HEAD: head", "VERDICT: PASS"], true),
                (["HEAD: wrong", "VERDICT: PASS"], false),
                (["VERDICT: FIX", "VERDICT: PASS"], false),
            ] {
                assert_eq!(
                    valid_answer(&lines.join(separator), "head"),
                    allowed,
                    "{separator:?} {lines:?}"
                );
            }
        }
    }

    #[test]
    fn combined_empty_tally_is_accepted() {
        assert!(valid_answer("HIGH/MED/LOW: none\nVERDICT: PASS", "head"));
        assert!(!valid_answer(
            "HIGH/MED/LOW: none\n- > VERDICT: PASS",
            "head"
        ));
    }
}

#[cfg(test)]
#[path = "landing_vote_record_tests.rs"]
mod record_tests;
