//! The route's record of a review seat whose vote can count: the Keeper admission saved
//! before launch, one decision taken from the finished run, and its delivery.
//!
//! It is on for a daemon that has `PG_URL`, `PG_TOKEN_FILE` and `PG_REVIEWER_TOKEN_DIR`.
//! The decision is saved in the run directory before any request, and the installed
//! `plangraph keeper-outbox` command sends it until the Keeper answers.
use crate::{
    checked_run_result::{serving_witness, verified_answer, REFERENCE},
    review_part_credit::Finding,
};

#[path = "seat_verdict_attempt.rs"]
mod attempt;
#[path = "seat_verdict_delivery.rs"]
mod delivery;
pub(crate) use attempt::{enroll, reject_unusable};
pub(crate) use delivery::start;
use pg_worker_core::{
    lane_delete::valid_sha,
    offline_seat::is_canonical_family,
    redact::redact_review_answer,
    review_finding::{finding_payload, with_findings},
    review_split::{parse_test_gaming_text, SeatVerdict, TestGaming},
    review_text::AnswerDecision,
    run::{record_io::atomic_write_private, scrub::resolve_commit_sha},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// One empty file per admitted run that still needs its decision or its delivery.
const MARKERS: &str = "seat-verdicts";
const DECISION: &str = "seat-verdict.json";
const SCOPE: &str = "seat_verdict_scope";
const FINDING_BYTES: usize = 600;

struct Keeper {
    url: String,
    reviewer_tokens: PathBuf,
}

fn keeper() -> Option<Keeper> {
    let set = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    set("PG_TOKEN_FILE")?;
    Some(Keeper {
        url: set("PG_URL")?,
        reviewer_tokens: set("PG_REVIEWER_TOKEN_DIR")?.into(),
    })
}

/// Run one installed outbox command and return its JSON reply.
fn outbox(arguments: &[&str], timeout: Duration) -> Result<Value, String> {
    let mut command = Command::new("plangraph");
    command.arg("keeper-outbox").args(arguments);
    let output = pg_worker_core::host_command::capture_with_environment(&mut command, timeout)
        .map_err(|error| format!("plangraph keeper-outbox did not run: {error}"))?;
    if !output.status.success() {
        let words = String::from_utf8_lossy(&output.stderr);
        return Err(pg_worker_core::redact::redact(words.trim()));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|_| "plangraph keeper-outbox gave no readable reply".to_owned())
}

/// A split part votes through reconciliation; a shadow and a native writer's own review
/// seat never vote.
fn can_vote(record: &Value, card: &Value) -> bool {
    record["role"] == "review"
        && record["review_group"].is_null()
        && record["review_shadow_for"].is_null()
        && card["native_writer_run"].is_null()
}

/// Admit an item-bound seat before it starts. An error means: do not start it. A seat of
/// an item that is not in review starts without admission and cannot vote.
pub(crate) fn admit(
    state: &Path,
    run_id: &str,
    record: &mut Value,
    card: &Value,
    repository: &Path,
) -> Result<(), String> {
    let Some(keeper) = keeper() else {
        return Ok(());
    };
    let Some(key) = record["item_key"]
        .as_str()
        .filter(|_| can_vote(record, card))
        .map(str::to_owned)
    else {
        return Ok(());
    };
    let diff = &card["diff_ref"];
    let named = |names: [&str; 2]| names.into_iter().find_map(|name| diff[name].as_str());
    // A review that names no head judges no particular commit, so it has no vote to admit.
    let Some(named_head) = named(["head_sha", "head"]) else {
        return Ok(());
    };
    let head = resolve_commit_sha(repository, named_head)
        .ok_or("the review head is not a commit of this checkout")?;
    let base = named(["base_sha", "base"]).and_then(|rev| resolve_commit_sha(repository, rev));
    let paths = crate::review_citation::diff_paths(repository, base.as_deref(), &head);
    // The diff that a seat without its own checkout dispatch is later checked against.
    let dispatch = crate::cli_review::Dispatch::new(repository, head.clone(), diff).ok();
    let bound = dispatch.and_then(|dispatch| dispatch.binding);
    // The marker comes first, so a daemon that stops right after the ack still finds the run.
    atomic_write_private(&state.join(MARKERS).join(run_id), b"")
        .map_err(|error| format!("the seat marker could not be saved: {error}"))?;
    let binding = outbox(
        &["seat-admit", &keeper.url, &key, &head, run_id],
        Duration::from_secs(40),
    )?;
    if let Some(why) = binding["skipped"].as_str() {
        record["seat_verdict_skipped"] = json!(why);
        return Ok(());
    }
    record["request"]["verdict_binding"] = binding;
    record[SCOPE] = json!({"base":base,"paths":paths,"binding":bound});
    Ok(())
}

/// The Keeper's family of a family or model name; unknown and ambiguous names have none.
fn family_of(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    let name = name.rsplit('/').next().unwrap_or_default();
    if is_canonical_family(name) {
        return Some(name.to_owned());
    }
    // D-1714: qodercli's Efficient alias serves an Alibaba model.
    if name == "efficient" {
        return Some("alibaba".into());
    }
    let reasoning = name
        .strip_prefix('o')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    let table: [(&str, &[&str]); 11] = [
        ("openai", &["gpt", "codex"]),
        ("xiaomi", &["mimo"]),
        ("meta", &["llama", "muse"]),
        ("deepseek", &["deepseek"]),
        ("alibaba", &["qwen"]),
        ("google", &["gemini"]),
        ("anthropic", &["claude", "sonnet", "opus", "haiku"]),
        ("zhipu", &["glm", "zhipu"]),
        ("nvidia", &["nemotron"]),
        ("xai", &["grok"]),
        ("subq", &["subq"]),
    ];
    let mut found = table.iter().filter(|(family, needles)| {
        (*family == "openai" && reasoning) || needles.iter().any(|needle| name.contains(needle))
    });
    let (family, _) = found.next()?;
    found.next().is_none().then(|| (*family).to_owned())
}

/// The serving family and the writer families it reviews, when it is independent of them.
fn independent(record: &Value, serving: &str) -> Result<(String, Vec<String>), &'static str> {
    let family = family_of(serving).ok_or("unknown_serving_family")?;
    let writers = record["given_writer_families"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|writer| writer.as_str().and_then(family_of))
        .collect::<Option<BTreeSet<_>>>()
        .filter(|writers| !writers.is_empty())
        .ok_or("unknown_writer_family")?;
    let covered: Vec<_> = writers
        .iter()
        .filter(|writer| **writer != family)
        .cloned()
        .collect();
    if covered.is_empty() || (family == "anthropic" && writers.contains("anthropic")) {
        return Err("reviewer_family_not_independent");
    }
    Ok((family, covered))
}

/// The changed paths that the admission saved.
fn scope_paths(record: &Value) -> Vec<String> {
    record[SCOPE]["paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|path| path.as_str().map(str::to_owned))
        .collect()
}

/// A line that opens a markdown list item.
fn list_item(text: &str) -> bool {
    let numbered = text.trim_start_matches(|c: char| c.is_ascii_digit());
    ["- ", "* ", "+ "].iter().any(|mark| text.starts_with(mark))
        || (numbered.len() < text.len() && numbered.starts_with(['.', ')']))
}

/// Words that add nothing about the change to "no findings" or "nothing".
const FILLER: &str = "actionable additional any apparent are at behavioral behavioural blocking \
    change changes code concrete correctness critical detected diff file flag for found further \
    here high identified in is line low major material meaningful med medium minor new notable \
    noted observed obvious of open other outstanding patch real relevant remaining report \
    reported security serious severity significant specific substantive such the this to was \
    were with";
const NOUNS: &str =
    "bug bugs concern concerns defect defects finding findings issue issues problem problems \
    regression regressions";

/// A cited line that only reports that nothing was found. A blocking line says so only when
/// its whole text does; a LOW line already when its first clause does.
fn states_nothing(description: &str, blocking: bool) -> bool {
    let text = description
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase();
    let mut clause = text.as_str();
    if !blocking {
        clause = clause.split(" - ").next().unwrap_or_default();
        clause = clause
            .split(['.', ',', ';', ':', '!', '(', '\u{2013}', '\u{2014}'])
            .next()
            .unwrap_or_default();
    }
    let mut words = clause
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty());
    let first = words.next().unwrap_or_default();
    let rest: Vec<_> = words.collect();
    let among = |list: &str, word: &str| list.split_whitespace().any(|known| known == word);
    let empty = rest
        .iter()
        .all(|word| among(FILLER, word) || among(NOUNS, word));
    match first {
        "none" | "nothing" | "n/a" => empty,
        "no" => empty && rest.iter().any(|word| among(NOUNS, word)),
        "lgtm" => rest.is_empty(),
        "looks" => matches!(rest[..], ["good" | "fine" | "correct"]),
        _ => false,
    }
}

/// Whether a severity line blocks, and its words after the path when it names one.
fn severity_words(line: &str) -> Option<(bool, String)> {
    let (severity, payload, _) = finding_payload(line)?;
    let words = crate::review_part_credit::cited_finding(line, |_| true)
        .map(|finding| finding.description)
        .unwrap_or_else(|| {
            let after_path = payload
                .split_once(" - ")
                .filter(|(path, _)| !path.trim().contains(' '));
            after_path.map_or(payload, |(_, words)| words).to_owned()
        });
    Some((severity != "LOW", words))
}

/// A code fence line at any depth, also one that opens a list item: where its run starts,
/// its mark and length, and whether nothing follows the run.
fn fence(line: &str) -> Option<(usize, char, usize, bool)> {
    let mut text = line.trim_start();
    if list_item(text) {
        text = text
            .split_once(' ')
            .map_or("", |(_, rest)| rest.trim_start());
    }
    let mark = text
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let rest = text.trim_start_matches(mark);
    let length = text.len() - rest.len();
    (length >= 3).then(|| {
        (
            line.len() - text.len(),
            mark,
            length,
            rest.trim().is_empty(),
        )
    })
}

/// The answer lines that say something of their own: no quote, no code block and no severity
/// line that only reports that nothing was found. The verdict and the findings read these.
fn said(answer: &str) -> String {
    let mut open: Option<(usize, char, usize)> = None;
    // Indented code starts only where no paragraph runs on: after a gap or in its own block.
    let (mut gap, mut list) = (true, false);
    let mut kept = Vec::new();
    for line in answer.lines() {
        let text = line.trim_start();
        if let Some((depth, mark, length)) = open {
            let closes = !list_item(text)
                && fence(line).is_some_and(|(at, found, run, bare)| {
                    bare && found == mark && run >= length && at <= depth + 3
                });
            open = open.filter(|_| !closes);
            gap = true;
            continue;
        }
        if let Some((depth, mark, length, _)) = fence(line) {
            open = Some((depth, mark, length));
            gap = true;
            continue;
        }
        if text.is_empty() || text.starts_with('>') {
            gap = true;
            continue;
        }
        let indented = line.starts_with("    ") || line.starts_with('\t');
        // In a list an indented item is nested, and text indented a little is its content.
        let nested = list && (list_item(text) || !line.starts_with("      "));
        if indented && gap && !nested {
            continue;
        }
        if text.len() == line.len() || list_item(text) {
            list = list_item(text);
        }
        gap = text.starts_with('#');
        let nothing =
            severity_words(line).is_some_and(|(blocking, words)| states_nothing(&words, blocking));
        if !nothing {
            kept.push(line);
        }
    }
    kept.join("\n")
}

/// Every cited finding of the lines that say something.
fn cited(answer: &str, paths: &[String]) -> Vec<Finding> {
    let scoped = |path: &str| paths.iter().any(|scope| scope == path);
    said(answer)
        .lines()
        .filter_map(|line| crate::review_part_credit::cited_finding(line, scoped))
        .collect()
}

/// Whether the answer holds one finding on a changed path.
fn validated(record: &Value, answer: &str) -> bool {
    let paths = scope_paths(record);
    cited(answer, &paths)
        .iter()
        .any(|finding| paths.contains(&finding.path))
}

struct Vote {
    family: String,
    ok: bool,
    reason: String,
}

/// The vote of a finished seat, or the first thing that is not proven.
fn vote(record: &Value, answer: Option<&str>) -> Result<Vote, &'static str> {
    if record["role"] != "review"
        || record["status"] != "completed"
        || record["exit_code"] != 0
        || !record["survivors"].is_null()
        || !record["review_binding_error"].is_null()
    {
        return Err("run_not_completed");
    }
    let binding = &record["request"]["verdict_binding"];
    let head = binding["head"]
        .as_str()
        .filter(|head| valid_sha(head))
        .ok_or("admission_incomplete")?;
    if binding["seat_run"] != record["run_id"] {
        return Err("admission_of_another_run");
    }
    if record["head_sha"].as_str().is_some_and(|seen| seen != head) {
        return Err("head_differs");
    }
    if !record[REFERENCE].is_object() {
        return Err("checked_result_refused");
    }
    let answer = answer.ok_or("no_answer")?;
    let verdict = verified_answer(record, answer, head).ok_or("no_checked_verdict")?;
    // A pass that names a blocking finding asks for changes.
    let ok = match with_findings(AnswerDecision::Review(verdict), &said(answer)).verdict() {
        SeatVerdict::Pass => true,
        SeatVerdict::RequestChanges | SeatVerdict::Fail => false,
        SeatVerdict::Pending => return Err("no_checked_verdict"),
    };
    let attempt = record["attempts"]
        .as_array()
        .and_then(|attempts| attempts.last())
        .ok_or("no_serving_witness")?;
    let witness = serving_witness(attempt).ok_or("no_serving_witness")?;
    let (family, covered) = independent(record, witness["family"].as_str().unwrap_or_default())?;
    let paths = scope_paths(record);
    if !validated(record, answer) {
        return Err("no_validated_finding");
    }
    // The reason also names a blocking finding outside the change, as it decided the vote.
    let mut findings = cited(answer, &paths);
    findings.retain(|finding| {
        paths.contains(&finding.path) || matches!(finding.severity.as_str(), "HIGH" | "MED")
    });
    if ok {
        let leg = &attempt["leg"];
        if crate::prompt::is_inline_only(leg) || leg["tool_mode"] == "prompt-only" {
            return Err("inline_only_pass");
        }
        if !crate::review_artifacts::has_repository_evidence(answer, &paths) {
            return Err("no_repository_read");
        }
        if parse_test_gaming_text(answer) != TestGaming::No {
            return Err("test_gaming_not_cleared");
        }
        if crate::review_test_evidence::required_for_record(record)
            && crate::review_test_evidence::reported(answer).is_none()
        {
            return Err("tests_not_reported");
        }
    }
    let mut reason = format!(
        "seat {} {} head {head} run {}",
        witness["model"].as_str().unwrap_or_default(),
        if ok { "PASS" } else { "FIX" },
        record["run_id"].as_str().unwrap_or_default(),
    );
    if !ok {
        let mut words = findings
            .iter()
            .map(|finding| {
                format!(
                    "\n{} {}:{} {}",
                    finding.severity, finding.path, finding.line, finding.description
                )
            })
            .collect::<String>();
        // The finding words are the seat's own; every other part of the reason is ours.
        let shas = [Some(head), record[SCOPE]["base"].as_str()]
            .into_iter()
            .flatten()
            .map(str::to_owned)
            .collect();
        let names = paths.iter().map(String::as_str).collect();
        words = redact_review_answer(&words, &shas, &names);
        let mut end = words.len().min(FINDING_BYTES);
        while !words.is_char_boundary(end) {
            end -= 1;
        }
        words.truncate(end);
        reason.push_str(&words);
    }
    reason.push_str(&format!("\ncovers: {}", covered.join(", ")));
    Ok(Vote { family, ok, reason })
}

/// The one decision of a finished seat: a vote with its words, or why there is none.
fn decision(record: &Value, answer: Option<&str>) -> Value {
    let binding = &record["request"]["verdict_binding"];
    match vote(record, answer) {
        Ok(vote) => json!({"binding":binding,"family":vote.family,"ok":vote.ok,
            "reason":vote.reason}),
        Err(why) => json!({"binding":binding,"no_vote":why}),
    }
}

#[cfg(test)]
#[path = "seat_verdict_record_tests.rs"]
mod tests;
