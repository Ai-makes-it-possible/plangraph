//! Review retries, the fast-check gate and writer continuation.
use super::{
    exit_of, infra_cause, prompt_text, rounds, stage, timing, Driver, FAST_CHECKS_BUSY,
    FAST_CHECK_BUSY_TRIES, INFRA_RERUNS, LEASE_SPENT, REVIEW_DEFERRED, REVIEW_SETUP_GAP,
    REVIEW_TRIES, STOPPED,
};
use serde_json::{json, Value};

/// Fast checks on `head`, rerun on the same head with backoff while they fail only on an
/// infrastructure refusal; no writer turn runs in between.
pub(super) fn fast_checks_through_infra(
    driver: &mut impl Driver,
    record: &mut Value,
    head: &str,
) -> Result<Result<(), String>, (i32, String)> {
    if record["fast_check_placements"][head].is_null() {
        if let Some(decision) = driver.place_fast_checks(record) {
            record["fast_check_placements"][head] = decision;
            driver.save(record).map_err(|error| (6, error))?;
        }
    }
    let mut placement = record["fast_check_placements"][head].clone();
    let mut attempt = 0;
    let mut busy_runs = 0;
    loop {
        if record["writer_place_released"] == true {
            record["writer_place_released"] = json!(false);
            record["capacity_wait"] = Value::Null;
            record["fast_checks"] = json!({"head":head,"status":"running"});
            driver.save(record).map_err(|error| (6, error))?;
        }
        let result = driver.fast_checks_at(head, &placement);
        if let Some(waits) = driver.cargo_check_waits() {
            record["cargo_check_waits"] = waits;
        }
        let Err(failure) = result else {
            return Ok(Ok(()));
        };
        if failure == STOPPED {
            return Err((10, STOPPED.into()));
        }
        if failure.starts_with("gate timed out:") {
            return Err((7, failure));
        }
        if exit_of(7, &failure) == LEASE_SPENT {
            return Err((LEASE_SPENT, failure));
        }
        let wait_reason = if failure.starts_with(FAST_CHECKS_BUSY) {
            // The writer's host is the fallback when the remote cannot complete these checks.
            let host_busy = failure.starts_with(&format!(
                "{FAST_CHECKS_BUSY}: {}:",
                pg_worker_core::fast_check_stamp::HOST_BUSY,
            ));
            let no_slot = failure.contains("none is reserved for checks; nothing to wait for");
            let waited = failure.contains(&format!("nothing checked; no receipt for {head}"));
            if let Some(remote) = placement["remote"]
                .as_str()
                .filter(|_| host_busy || no_slot || waited)
            {
                placement = json!({
                    "host": record["host"].as_str().unwrap_or("local"),
                    "remote": null,
                    "reason": if host_busy {
                        "remote check timed out under load"
                    } else if no_slot {
                        "remote pool has no dedicated check slot"
                    } else {
                        "remote check slot wait expired"
                    },
                    "fallback_from": remote,
                });
                record["fast_check_placements"][head] = placement.clone();
                driver.save(record).map_err(|error| (6, error))?;
                continue;
            }
            busy_runs += 1;
            record["fast_checks"] = json!({"head":head, "status":"busy", "output":failure});
            if busy_runs == FAST_CHECK_BUSY_TRIES {
                driver.save(record).map_err(|e| (6, e))?;
                return Err((7, failure));
            }
            Some(failure.as_str())
        } else {
            let Some(cause) = infra_cause(&failure) else {
                return Ok(Err(failure));
            };
            if attempt >= INFRA_RERUNS {
                record["fast_checks"] =
                    json!({"head":head, "status":"unavailable", "cause":cause, "output":failure});
                return Err((
                    4,
                    format!(
                        "gate_unavailable: {cause} on {head} after {attempt} reruns: {failure}"
                    ),
                ));
            }
            (cause != "disk_low").then_some(cause)
        };
        attempt += 1;
        record["fast_check_infra_reruns"] =
            json!(record["fast_check_infra_reruns"].as_u64().unwrap_or(0) + 1);
        if let Some(reason) = wait_reason {
            record["capacity_wait"] = json!({
                "phase":"fast-checks", "reason":reason, "host":placement["host"],
                "since":pg_worker_core::run::finalize::now(), "attempt":attempt,
            });
            record["writer_place_released"] = json!(true);
            driver.save(record).map_err(|e| (6, e))?;
        }
        driver.infra_wait(attempt);
    }
}
/// Stop rule after a REQUEST_CHANGES round, given the confirmed HIGH+MED count of every
/// round so far: the round progress rule of `round_progress`, applied to the round just
/// finished. The one seam a later stop rule replaces.
pub(crate) fn round_stop(counts: &[u64]) -> Option<&'static str> {
    if counts.len() as u64 >= crate::round_progress::MAX_ROUNDS {
        return Some("round_cap");
    }
    crate::round_progress::stop_reason(counts, counts.len() as u64, false)
}
/// HIGH+MED (P1/P2) finding lines of a review text.
pub(crate) fn high_med(text: &str) -> u64 {
    text.lines()
        .filter(|line| crate::pre_review::finding_description(line).is_some())
        .count() as u64
}
/// The last publication refusal still relevant to the recorded reviewed head.
pub(super) fn latest_push_failure(record: &Value) -> Option<&str> {
    let failure = record["push_failures"].as_array()?.last()?;
    (record["review"]["head"] == failure["head"])
        .then(|| failure["output"].as_str())
        .flatten()
}

/// Whether the tracked or legacy review budget is exhausted.
pub(super) fn round_cap(record: &Value) -> bool {
    if rounds::tracked(record) {
        return rounds::at_cap(record);
    }
    record["review_rounds"].as_u64().unwrap_or(0) >= crate::round_progress::MAX_ROUNDS
}

/// Save a publication refusal and return the current retry count.
pub(super) fn push_failure(record: &mut Value, head: &str, failure: &str) -> usize {
    let history = record
        .as_object_mut()
        .unwrap()
        .entry("push_failures")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .unwrap();
    history.push(json!({
        "head":head, "output":failure, "at":chrono::Utc::now().to_rfc3339()
    }));
    let retries = record["push_retry_count"]
        .as_u64()
        .unwrap_or(0)
        .saturating_add(1);
    record["push_retry_count"] = json!(retries);
    usize::try_from(retries).unwrap_or(usize::MAX)
}

/// Resume the writer with any admitted steering messages.
pub(super) fn resume(
    driver: &mut impl Driver,
    record: &mut Value,
    session: &str,
    prompt: &str,
) -> Result<(), (i32, String)> {
    let messages = driver.pending_steer(record).map_err(|e| (7, e))?;
    for entry in &messages {
        if let Some(admission) = &entry.admission {
            crate::native_writer_scope::record_admission(record, admission);
        }
    }
    let prompt = if messages.is_empty() {
        prompt.to_owned()
    } else {
        let steer = messages
            .iter()
            .map(|entry| match &entry.admission {
                Some(grant) => format!(
                    "{}\nAuthorized by {}: {}.",
                    entry.message,
                    grant.decision,
                    grant.add_items.join(", ")
                ),
                None => entry.message.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        format!(
            "Parent steering messages for this run:\n\n{}\n\n{prompt}",
            prompt_text::quote("STEERING", &steer)
        )
    };
    record["resumes"] = json!(record["resumes"].as_u64().unwrap_or(0) + 1);
    timing::execute_turn(driver, record, Some(session), &prompt)?;
    if !messages.is_empty() {
        record.as_object_mut().unwrap().remove("check_fix_from");
        crate::native_steer::delivered(record, &messages);
        driver.save(record).map_err(|e| (6, e))?;
    }
    Ok(())
}
/// An actionable vote must resolve the head the writer sent.
pub(crate) fn actionable_review(review: &Value, head: &str) -> bool {
    review["head"] == head
        && ["ACCEPT", "REQUEST_CHANGES"].contains(&review["verdict"].as_str().unwrap_or(""))
}

/// Keep the verdict validator's diagnosis when asking for another answer.
pub(crate) fn review_answer_reason(review: &Value) -> &str {
    review["reason"].as_str().unwrap_or("weak_verdict")
}

/// Retry an ordinary missing verdict. A seat that needs driver test evidence leaves a setup gap.
pub(super) fn review_round(
    driver: &mut impl Driver,
    head: &str,
    previous: Option<&Value>,
) -> Result<Value, (i32, String)> {
    let mut last = String::from("no review run");
    for _ in 0..REVIEW_TRIES {
        match driver.review(head, previous) {
            Ok(review) if review["head"] == head && review["status"] == REVIEW_DEFERRED => {
                return Ok(review)
            }
            Ok(review) if actionable_review(&review, head) => return Ok(review),
            Ok(review) if review["status"] == "client_missing" => {
                return Err((
                    10,
                    review["reason"]
                        .as_str()
                        .unwrap_or("client_missing")
                        .to_owned(),
                ));
            }
            Ok(review) if review["head"] == head && review["status"] == "base_stale" => {
                return Ok(review);
            }
            Ok(review) if review["status"] == "review_running" => {
                return Err((
                    4,
                    review["reason"]
                        .as_str()
                        .unwrap_or("review_running")
                        .to_owned(),
                ));
            }
            Ok(review)
                if review["head"] == head
                    && crate::native_review_verdict::missing_driver_tests(&review) =>
            {
                return Err((
                    4,
                    format!(
                        "{REVIEW_SETUP_GAP}: {} on {head}",
                        crate::native_review_verdict::TESTS_UNAVAILABLE
                    ),
                ));
            }
            Ok(review) => last = review_answer_reason(&review).to_owned(),
            Err(error) => last = error,
        }
    }
    Err((
        4,
        format!("weak_verdict: no review run returned a verdict on {head}: {last}"),
    ))
}
/// Run the short pre-review gates and check that they left HEAD intact.
pub(super) fn final_gates(
    driver: &mut impl Driver,
    record: &mut Value,
    head: &str,
) -> Result<(), (i32, String)> {
    let started = stage::now();
    let gates = driver.pre_review_gates();
    stage::record(record, "final_gates", head, started);
    gates.map_err(|e| (exit_of(7, &e), e))?;
    if driver.head().map_err(|e| (7, e))? != head {
        return Err((7, "HEAD changed during final gates".into()));
    }
    stage::reached(record, stage::Reached::GatesPassed, head);
    Ok(())
}
