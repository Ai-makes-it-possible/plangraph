//! Apply the Keeper seat checks to the completed record named by a chain vote.
use super::Request;
use pg_worker_core::{
    review_split::{has_files_read, SeatVerdict},
    review_text::answer_verdict,
    run::{
        chain_record::{Seat, Witness},
        review_quota,
    },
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
        if self.require_diff_head && review["head_sha"] != self.head {
            return Err(io::Error::other("review diff head mismatch"));
        }
        let completion = &review["completion"];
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
        let model = &review["served_model"];
        let replay = self.replay_finish(review, serving, attempts, seat)?;
        let finish = review
            .get("finish_reason")
            .filter(|value| truthy(value))
            .unwrap_or(&completion["finish_reason"]);
        let finish = replay.or_else(|| finish.as_str());
        let valid_finish = |finish: &Value| matches!(finish.as_str(), Some("stop" | "end_turn"));
        let cli = kind == Witness::CliReported || review["witness_kind"] == "cli_reported";
        let one_attempt = one_serving_attempt(attempts, model);
        if cli
            && (!self.allow_cli_reported
                || review["head_sha"] != completion["head_sha"]
                || review["verdict"] != "pass"
                || review["test_gaming"] != false
                || !one_attempt
                || serving["witness_kind"] != "cli_reported"
                || serving["served_model"] != *model)
        {
            return Err(io::Error::other(CLI_INCOMPLETE));
        }
        let text = if attempts.len() > 1 {
            &serving["stdout_tail"]
        } else {
            &review["stdout_tail"]
        };
        let required = review["chosen_leg"]["id"]
            .as_str()
            .is_some_and(|id| self.required_seat_legs.contains(id));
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
            || completion["head_sha"] != seat.through
            || !matches!(finish, Some("stop" | "end_turn"))
            || [review, completion]
                .into_iter()
                .filter_map(|row| row.get("finish_reason"))
                .any(|finish| !valid_finish(finish))
            || !one_attempt
            || !text.as_str().is_some_and(|answer| {
                passing_answer(answer, self.seat_only) && (!required || has_files_read(answer))
            })
            || Witness::from_source(&review["witness_kind"]) != Some(kind)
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

/// Earlier attempts can precede the serving attempt only when the provider refused quota.
fn one_serving_attempt(attempts: &[Value], model: &Value) -> bool {
    if matches!(attempts, [row] if row.as_object().is_some_and(serde_json::Map::is_empty)) {
        return true;
    }
    if !attempts.iter().all(Value::is_object) {
        return false;
    }
    let mut real = attempts
        .iter()
        .rev()
        .filter(|attempt| attempt["status"] != "skipped");
    real.next()
        .is_some_and(|last| last["status"] == "completed" && last["served_model"] == *model)
        && real.all(|attempt| {
            let stdout = &attempt["stdout_tail"];
            let stderr = &attempt["stderr_tail"];
            matches!(attempt["status"].as_str(), Some("failed" | "limited"))
                && [stdout, stderr]
                    .iter()
                    .all(|tail| !truthy(tail) || tail.is_string())
                && review_quota::reason(
                    stdout.as_str().unwrap_or_default(),
                    stderr.as_str().unwrap_or_default(),
                )
                .is_some()
        })
}

/// Require a single clear passing footer and one standalone test-gaming answer.
fn passing_answer(answer: &str, explicit: bool) -> bool {
    static VERDICT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^[\s>#*_`-]*verdict[*_`]*(?:[\s*_`]*:[\s*_`]*|[ \t]+)(.*)$").unwrap()
    });
    static GAMING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^TEST[_-]GAMING:[ \t]*(.*)$").unwrap());
    static NO_GAMING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^no(?:\s+-\s+[^|]+)?$").unwrap());
    let verdicts = answer
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            VERDICT
                .captures(line)
                .map(|caps| (index, caps[1].trim().to_ascii_lowercase()))
        })
        .collect::<Vec<_>>();
    let Some((last, verdict)) = verdicts.last() else {
        return false;
    };
    let word = verdict
        .trim_start_matches(['*', '_', '`'])
        .split(|c: char| !c.is_ascii_alphabetic())
        .next();
    let mut gaming = answer.lines().filter_map(|line| GAMING.captures(line));
    answer_verdict(&Value::Null, answer) == Some(SeatVerdict::Pass)
        && (!explicit || matches!(word, Some("pass" | "accept")))
        && verdicts.iter().all(|(_, value)| value == verdict)
        && gaming
            .next()
            .is_some_and(|caps| NO_GAMING.is_match(caps[1].trim()))
        && gaming.next().is_none()
        && answer
            .lines()
            .skip(last + 1)
            .all(|line| line.trim().is_empty() || GAMING.is_match(line))
}
