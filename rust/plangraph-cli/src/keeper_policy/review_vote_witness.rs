//! Apply the Keeper seat checks to the completed record named by a chain vote.
use super::Request;
use pg_worker_core::{
    changelog_docs::text_lines,
    review_split::{
        has_files_read, key_tail, normalize_head_tail, python_whitespace, unquoted_lines,
        SeatVerdict,
    },
    review_text::{answer_verdict, consistent_record_answers, names_high},
    run::chain_record::{Seat, Witness},
    writer_families::resolve_families,
};
use regex::Regex;
use serde_json::Value;
use std::{io, sync::LazyLock};

const NOT_PASSING: &str = "review is not a passing witnessed seat";
const CLI_INCOMPLETE: &str = "CLI seat is not permitted or complete";
const GATEWAY: &str = "response-side-gateway-call-log";

impl Request {
    /// Validate the cited serving attempt and its completion before crediting the receipt.
    pub(super) fn check_witness(
        &self,
        review: &Value,
        seat: &Seat,
        kind: Witness,
    ) -> io::Result<()> {
        let completion = &review["completion"];
        if !self.names_head(&seat.through)
            || review["head_sha"] != seat.through
            || completion["head_sha"] != seat.through
        {
            return Err(io::Error::other("review diff head mismatch"));
        }
        let binding = &review["review_binding"];
        if (!binding.is_null() || !completion["review_binding"].is_null())
            && (!binding.is_object()
                || binding != &completion["review_binding"]
                || binding["head_sha"] != completion["head_sha"]
                || binding["head_sha"] != review["head_sha"]
                || !hex(&binding["base_sha"], 40)
                || !hex(&binding["diff_sha256"], 64))
        {
            return Err(io::Error::other("review diff binding mismatch"));
        }
        if !self.expected_binding.is_null() && self.expected_binding != *binding {
            return Err(io::Error::other(
                "review diff does not match expected binding",
            ));
        }
        let attempts = review["attempts"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let serving = attempts
            .iter()
            .rev()
            .find(|row| row.is_object() && row["status"] != "skipped")
            .unwrap_or(&Value::Null);
        let answers = consistent_record_answers(review, &seat.through, &seat.served_family);
        let model = &review["served_model"];
        let replay = self.replay_finish(review, serving, attempts, seat)?;
        let finish = review
            .get("finish_reason")
            .filter(|value| truthy(value))
            .unwrap_or(&completion["finish_reason"]);
        let finish = replay.or_else(|| finish.as_str());
        let valid_finish = |finish: &Value| matches!(finish.as_str(), Some("stop" | "end_turn"));
        let cli = kind == Witness::CliReported || review["witness_kind"] == "cli_reported";
        let one_attempt = one_serving_attempt(attempts, serving, model)?;
        if cli
            && (!self.allow_cli_reported
                || review["verdict"] != "pass"
                || review["test_gaming"] != false
                || !one_attempt
                || serving["witness_kind"] != "cli_reported"
                || serving["served_model"] != *model)
        {
            return Err(io::Error::other(CLI_INCOMPLETE));
        }
        let leg_fields = [
            leg_id(&review["chosen_leg"]),
            leg_id(&serving["leg"]),
            &completion["leg"],
        ];
        let leg = leg_fields
            .iter()
            .find_map(|field| field.as_str())
            .filter(|leg| !leg.is_empty());
        let required = leg.is_some_and(|id| self.required_seat_legs.contains(id));
        if model != &seat.served_model
            || model == "unwitnessed"
            || review
                .get("served_family")
                .is_some_and(|family| family != &seat.served_family)
            || [review, &review["plan"], &review["chosen_leg"]]
                .into_iter()
                .any(pinned)
            || truthy(&review["override_reason"])
            || review["plan"]["p_source"] == "override"
            || !pg_worker_core::review_text::completed_seat(review)
            || !matches!(finish, Some("stop" | "end_turn"))
            || [review, completion]
                .into_iter()
                .filter_map(|row| row.get("finish_reason"))
                .any(|finish| !valid_finish(finish))
            || !one_attempt
            || !answers.is_some_and(|(answer, tail)| {
                std::iter::once(&answer).chain(tail.iter()).all(|answer| {
                    passing_answer(review, answer, self.seat_only)
                        && (!required || has_files_read(answer))
                        && !names_high(answer)
                })
            })
            || Witness::from_source(&review["witness_kind"]) != Some(kind)
            || leg.is_none_or(|leg| leg_fields.into_iter().any(|field| !optional_eq(field, leg)))
            || !agrees_with_completion(review, completion, serving, seat, finish)
            || (attempts.len() == 1
                && serving["stdout_tail"].as_str().is_some_and(|answer| {
                    !exact_answer_head(answer, &seat.through)
                        || names_high(answer)
                        || answer_verdict(&Value::Null, answer)
                            .is_some_and(|verdict| verdict != SeatVerdict::Pass)
                }))
        {
            return Err(io::Error::other(NOT_PASSING));
        }
        #[cfg(test)]
        let python = crate::test_python::command;
        #[cfg(not(test))]
        let python = || pg_worker_core::writer_families::python_command(None);
        let models = [seat.served_model.clone()].into();
        let families = resolve_families(&models, &python).map_err(io::Error::other)?;
        if families.get(&seat.served_model).and_then(Option::as_deref)
            != Some(seat.served_family.as_str())
        {
            return Err(io::Error::other(NOT_PASSING));
        }
        Ok(())
    }

    /// Train deltas require an authenticated attempt and the original prompt and exclusions.
    fn replay_finish<'a>(
        &self,
        review: &'a Value,
        serving: &'a Value,
        attempts: &[Value],
        seat: &Seat,
    ) -> io::Result<Option<&'a str>> {
        let Some((prompt, excluded)) = &self.train_delta else {
            return if review["review_document"] == "train_delta" {
                Err(io::Error::other(
                    "train delta seat requires replay evidence",
                ))
            } else {
                Ok(None)
            };
        };
        if review["witness_kind"] != GATEWAY
            || serving["witness_kind"] != GATEWAY
            || serving["status"] != "completed"
            || serving["served_model"] != review["served_model"]
        {
            return Err(io::Error::other(
                "train delta needs an authenticated serving attempt",
            ));
        }
        if review["review_brief_sha256"] != *prompt {
            return Err(io::Error::other("train delta prompt binding mismatch"));
        }
        if excluded.contains(&seat.served_family) {
            return Err(io::Error::other(
                "reviewer family wrote part of the train delta",
            ));
        }
        if let Some(finish) = serving.get("finish_reason") {
            return Ok(Some(finish.as_str().unwrap_or_default()));
        }
        if !truthy(&review["finish_reason"])
            && review["completion"]["finish_reason"].is_null()
            && attempts
                .iter()
                .filter(|attempt| attempt["status"] != "skipped")
                .count()
                == 1
        {
            return Ok(review["events"]
                .as_array()
                .into_iter()
                .flatten()
                .rev()
                .find(|event| event["event"] == "opencode_step_finish")
                .and_then(|event| event["finish_reason"].as_str()));
        }
        Ok(None)
    }
}

/// Read a routed leg's identifier, including old attempt rows with a bare identifier.
fn leg_id(leg: &Value) -> &Value {
    if leg.is_object() {
        &leg["id"]
    } else {
        leg
    }
}

/// An optional structured field can corroborate the evidence or be absent.
fn optional_eq<T>(value: &Value, expected: T) -> bool
where
    Value: PartialEq<T>,
{
    value.is_null() || *value == expected
}

/// Reject disagreements in the serving attempt and completion after checking their required fields.
fn agrees_with_completion(
    review: &Value,
    completion: &Value,
    serving: &Value,
    seat: &Seat,
    finish: Option<&str>,
) -> bool {
    let passed = |value: &Value| {
        value.is_null()
            || value.as_str().is_some_and(|value| {
                value.eq_ignore_ascii_case("pass") || value.eq_ignore_ascii_case("accept")
            })
    };
    optional_eq(&completion["run_id"], seat.run_id.as_str())
        && optional_eq(
            &completion["event_id"],
            format!("{}:completion", seat.run_id),
        )
        && optional_eq(
            &completion["idempotency_key"],
            format!("{}:completed", seat.run_id),
        )
        && optional_eq(&completion["event"], "DONE")
        && optional_eq(&completion["status"], "completed")
        && optional_eq(&completion["rc"], 0)
        && optional_eq(&serving["exit_code"], 0)
        && optional_eq(&serving["served_family"], seat.served_family.as_str())
        && (serving["witness_kind"].is_null() || serving["witness_kind"] == review["witness_kind"])
        && [
            &review["finish_reason"],
            &completion["finish_reason"],
            &serving["finish_reason"],
        ]
        .into_iter()
        .all(|value| value.is_null() || value.as_str().is_some_and(|reason| Some(reason) == finish))
        && passed(&review["verdict"])
        && passed(&serving["verdict"])
        && [&review["test_gaming"], &serving["test_gaming"]]
            .into_iter()
            .all(|value| optional_eq(value, false))
}

/// When an answer names the reviewed head, every declaration must agree with the receipt.
fn exact_answer_head(answer: &str, head: &str) -> bool {
    unquoted_lines(answer)
        .filter_map(|line| key_tail(line, "HEAD"))
        .all(|tail| normalize_head_tail(tail) == head)
}

/// Check the exact lowercase digest shape carried by a completed review binding.
fn hex(value: &Value, length: usize) -> bool {
    value.as_str().is_some_and(|value| {
        value.len() == length
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// A field is pinned whenever it is present and is anything other than false.
fn pinned(row: &Value) -> bool {
    ["pin", "pinned", "spawn_pin"]
        .into_iter()
        .any(|key| row.get(key).is_some_and(|value| value != false))
}

/// The existing Keeper record format treats empty values as absent overrides.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

/// Use the ordinary Keeper witness predicate when earlier attempts may contain quota evidence.
fn one_serving_attempt(attempts: &[Value], serving: &Value, model: &Value) -> io::Result<bool> {
    use std::{
        io::Seek,
        process::Stdio,
        time::{Duration, Instant},
    };

    match attempts {
        [] => return Ok(false),
        [row] => {
            return Ok(row.as_object().is_some_and(|fields| {
                fields.is_empty() || row["status"] == "completed" && row["served_model"] == *model
            }))
        }
        _ => {}
    }
    let mut input = tempfile::tempfile()?;
    // The quota predicate reads only failed attempts. Give it serving identity without answer text.
    let identity =
        serde_json::json!({"status":serving["status"], "served_model":serving["served_model"]});
    let attempts: Vec<_> = attempts
        .iter()
        .map(|row| {
            if std::ptr::eq(row, serving) {
                &identity
            } else {
                row
            }
        })
        .collect();
    serde_json::to_writer(&mut input, &(attempts, model))?;
    input.rewind()?;
    let mut python = pg_worker_core::writer_families::python_command(None);
    #[cfg(test)]
    if std::env::var_os("PG_SPAWND_PYTHON").is_none() {
        python = crate::test_python::command();
    }
    python
        .args([
            "-c",
            concat!(
        "import json, sys; from plangraph.keeper.evidence_spawner import _one_serving_attempt; ",
        "sys.stdout.write(json.dumps(_one_serving_attempt(*json.load(sys.stdin))))"
    ),
        ])
        .stdin(Stdio::from(input));
    let output = pg_worker_core::host_command::capture_with_stdin(
        &mut python,
        Instant::now() + Duration::from_secs(4),
    )?;
    if !output.status.success() {
        return Err(io::Error::other("Keeper serving-attempt check failed"));
    }
    serde_json::from_slice(&output.stdout).map_err(io::Error::other)
}

/// Require a single clear passing footer and one standalone test-gaming answer on normalized lines.
fn passing_answer(review: &Value, answer: &str, explicit: bool) -> bool {
    static VERDICT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^[\s\x1c-\x1f>#*_`-]*verd[iİı]ct[*_`]*(?:[\s\x1c-\x1f*_`]*:[\s\x1c-\x1f*_`]*(.*)|",
            r"[ \t]+([*_`]*(?:[a-zİı]+|request[ _-]+changes|no[ -]+go)[*_`]*[.,;:!]*[ \t]*))$"
        ))
        .unwrap()
    });
    static GAMING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^TEST[_-]GAM[iİı]NG:[ \t]*(.*)$").unwrap());
    static NO_GAMING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^no(?:[\s\x1c-\x1f]+-[\s\x1c-\x1f]+[^|]+)?$").unwrap());
    let lines = || text_lines(answer);
    let verdicts = lines()
        .enumerate()
        .filter_map(|(index, line)| {
            VERDICT.captures(line).map(|caps| {
                let tail = caps.get(1).or_else(|| caps.get(2)).unwrap().as_str();
                (index, tail.trim_matches(python_whitespace).to_lowercase())
            })
        })
        .collect::<Vec<_>>();
    let Some((last, verdict)) = verdicts.last() else {
        return false;
    };
    let word = verdict
        .trim_start_matches(['*', '_', '`'])
        .split(|c: char| !c.is_ascii_alphabetic())
        .next();
    let mut gaming = lines().filter_map(|line| GAMING.captures(line));
    (!explicit || matches!(word, Some("pass" | "accept")))
        && verdicts.iter().all(|(_, value)| value == verdict)
        && gaming
            .next()
            .is_some_and(|caps| NO_GAMING.is_match(caps[1].trim_matches(python_whitespace)))
        && gaming.next().is_none()
        && lines()
            .skip(last + 1)
            .all(|line| line.trim_matches(python_whitespace).is_empty() || GAMING.is_match(line))
        && answer_verdict(review, answer) == Some(SeatVerdict::Pass)
}

#[cfg(test)]
#[test]
fn witness_refuses_text_after_the_verdict_at_every_python_line_boundary() {
    for separator in [
        "\n", "\r", "\r\n", "\x0b", "\x0c", "\x1c", "\x1d", "\x1e", "\u{85}", "\u{2028}",
        "\u{2029}",
    ] {
        let verdict = format!("TEST-GAMING: no\nVERDICT: PASS{separator}");
        assert!(
            passing_answer(&Value::Null, &verdict, true),
            "{separator:?}"
        );
        assert!(
            !passing_answer(&Value::Null, &format!("{verdict}more text"), true),
            "{separator:?}"
        );
    }
}
