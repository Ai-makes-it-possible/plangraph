//! Publish the native batch's review result against its saved write receipt.
use super::{Actions, Driver, StepActions};
use crate::late_review;
use pg_spawnd::step_runner::ReviewAttempt;
use pg_worker_core::{
    landing_vote,
    review_split::{needs_review_parts, unquoted_lines},
    review_text::{finding_head, high_findings, stated_identity},
    run::{
        chain_record::{self, Receipt, Seat, Step, Vote, WaitingSeat, Witness, Write},
        record::valid_run_id,
    },
    writer_families::{keeper_families, python_command, resolve_families, writer_families},
};
use serde_json::{json, Value};
use std::path::Path;

impl Actions {
    /// Resume the admitted head using the write receipt and the existing seat transport.
    pub(super) fn batch_review(
        &mut self,
        head: &str,
        stamp: &str,
    ) -> Result<ReviewAttempt, String> {
        self.clean_head(Some(head))?;
        let repos = crate::prompt::repos();
        let registered =
            crate::checked_run_result::repository_in(&Value::Null, &self.host.repo, &repos)
                .and_then(|id| pg_worker_core::lane_repo::parse(&repos[&id].remote));
        let origin = pg_worker_core::lane_repo::destination(&self.host.repo, "origin")?;
        if registered.as_ref() != Some(&origin) || origin.path != self.services.repo {
            return Err("review repository is not configured".into());
        }
        if needs_review_parts(&self.host.cwd, &self.services.base, head)? {
            return Err(pg_spawnd::step_runner::BATCH_REVIEW_TOO_LARGE.into());
        }
        let attempt = self
            .review_attempt_id
            .ok_or("batch review has no step attempt")?;
        let state = self.host.state.clone();
        let run = self.host.run_id.clone();
        let previous = chain_record::read_bound::<Vote>(&state, &run, None)
            .map_err(|error| error.to_string())?;
        let stale = previous.as_ref().is_some_and(|row| {
            row.detail.head == head
                && row.common.state == "waiting"
                && row
                    .common
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with("base_stale:"))
        });
        let mut write = chain_record::read_bound::<Write>(&state, &run, None)
            .map_err(|error| error.to_string())?;
        if write.as_ref().is_some_and(|row| {
            row.common.repository != self.services.repo
                || !row
                    .common
                    .items
                    .iter()
                    .map(|item| &item.key)
                    .eq(&self.items)
                || row.detail.head != head
        }) {
            return Err(
                "write receipt differs from the admitted repository, roster or head".into(),
            );
        }
        let renew = self.renew();
        let refresh = stale
            || write
                .as_ref()
                .is_none_or(|row| row.common.state == "check_failed");
        let legacy_checked = write.is_none()
            && self.record["fast_checks"]["status"] == "passed"
            && self.record["fast_checks"]["head"] == head
            && self.record["review_base"]["head"] == head
            && self.record["review_base"]["base"] == self.services.base;
        let refreshed = if renew.is_ok() && legacy_checked && !stale {
            // Version 1 saved the green stamp and basis in the writer record.
            self.stamp(head, Some(stamp))?;
            let old_basis = self.record["review_base"].clone();
            self.record["review_base"]["diff_base"] = json!(self.services.base);
            self.record["fast_checks"]["review_base"] = self.record["review_base"].clone();
            if self.record["review_ready"]["review_base"] == old_basis {
                self.record["review_ready"]["review_base"] = self.record["review_base"].clone();
            }
            self.host.save(&self.record)?;
            let result = self.save_checked_head(head, self.record["review_base"].clone(), stamp);
            write = chain_record::read_bound::<Write>(&state, &run, None)
                .map_err(|error| error.to_string())?;
            result
        } else if renew.is_ok() && refresh {
            let result = self.fast_checks(head);
            write = chain_record::read_bound::<Write>(&state, &run, None)
                .map_err(|error| error.to_string())?;
            result.map(|_| ())
        } else {
            renew
        };
        let python_src = self.host.python_src.clone();
        let trusted_python = || python_command(python_src.as_deref());
        let families = writer_families(
            &self.host.cwd,
            &self.services.base,
            head,
            &[super::super::WRITER_MODEL],
            &trusted_python,
        )?;
        self.record["item_keys"] = json!(self.items);
        self.host.save(&self.record)?;
        let mut result = match refreshed {
            Err(reason) if keeper_unavailable(&reason) => {
                json!({"head":head,"status":"deferred_to_batch_seat","reason":reason})
            }
            Err(reason) if reason == "native review basis differs from the active batch" => {
                json!({"head":head,"status":"base_stale","reason":"base_stale: review basis is still moving"})
            }
            Err(reason) => return Err(reason),
            Ok(()) => {
                let write = write
                    .as_ref()
                    .ok_or("review requires write.json for the admitted head and check stamp")?;
                if write.common.state != "checked"
                    || write.detail.basis != self.record["review_base"]
                    || write.detail.basis["diff_base"] != self.services.base
                    || write.detail.check_stamp != stamp
                    || write.detail.saved_step.is_empty()
                {
                    return Err(
                        "review requires write.json for the admitted head and check stamp".into(),
                    );
                }
                self.stamp(head, Some(stamp))?;
                self.host.review_run_with_families(
                    head,
                    self.previous_review.as_ref(),
                    Some((&families, attempt)),
                )?
            }
        };
        if result["head"] != head {
            return Err("native review returned another head".into());
        }
        if result["batch_review_pair"] == true && self.record["batch_review_pair"] != true {
            self.record["batch_review_pair"] = json!(true);
            self.host.save(&self.record)?;
        }
        let receipt = result
            .as_object_mut()
            .and_then(|fields| fields.remove("batch_review_receipt"));
        let pending = receipt.as_ref().and_then(Value::as_str).map(Path::new);
        if pending.is_some() {
            result["batch_review_attempt"] = json!(attempt.1);
        }
        if result["verdict"].is_string() && result["review_basis"] != self.record["review_base"] {
            result["status"] = json!("base_stale");
            result["reason"] = json!("base_stale: saved review used the previous basis");
        }
        let mut vote = Receipt {
            common: match write {
                Some(write) => write.common,
                None => self.admitted_common(None)?,
            },
            detail: Vote {
                head: head.into(),
                basis: self.record["review_base"].clone(),
                writer_families: families,
                seats: Vec::new(),
                waiting: Vec::new(),
                witnesses: Default::default(),
            },
        };
        let waiting = match result["status"].as_str() {
            Some("base_stale" | "review_running" | "deferred_to_batch_seat") => {
                if result["status"] == "base_stale" {
                    if let Some(pending) = pending {
                        late_review::settle_batch(pending, None)?;
                    }
                }
                let reason = result["reason"]
                    .as_str()
                    .unwrap_or("no eligible review seat");
                vote.common.state = "waiting".into();
                vote.common.reason = Some(reason.into());
                let seat = result["run_id"].as_str().unwrap_or("review");
                let now = chrono::Utc::now();
                let next_try = previous
                    .as_ref()
                    .filter(|row| row.detail.head == head)
                    .and_then(|row| row.detail.waiting.first())
                    .filter(|wait| {
                        wait.seat == seat && wait.reason == reason && wait.next_try > now
                    })
                    .map_or(now + chrono::TimeDelta::seconds(60), |wait| wait.next_try);
                let next_try = result["expected_end"]
                    .as_f64()
                    .and_then(|deadline| {
                        chrono::DateTime::from_timestamp_millis((deadline * 1000.0).ceil() as i64)
                    })
                    .filter(|deadline| *deadline > now)
                    .map_or(next_try, |deadline| next_try.min(deadline));
                vote.detail.waiting.push(WaitingSeat {
                    seat: seat.into(),
                    reason: reason.into(),
                    next_try,
                });
                Some((reason.to_owned(), next_try))
            }
            _ => {
                let count = if self.record["batch_review_pair"] == true
                    || result["batch_review_pair"] == true
                {
                    2
                } else {
                    1
                };
                if let Err(reason) = decision(
                    &mut vote,
                    &result,
                    &self.services.base,
                    count,
                    &trusted_python,
                ) {
                    if let Some(pending) = pending {
                        late_review::settle_batch(pending, Some(&result))?;
                    }
                    return Err(reason);
                }
                if let Some(pending) = pending {
                    late_review::settle_batch(pending, Some(&result))?;
                }
                None
            }
        };
        if previous.as_ref().is_none_or(|prior| {
            prior.detail != vote.detail || prior.common.state != vote.common.state
        }) {
            vote.common.attempt = previous
                .as_ref()
                .map_or(1, |row| row.common.attempt.saturating_add(1));
            vote.common.time = chrono::Utc::now();
            chain_record::write(&state, &vote).map_err(|error| error.to_string())?;
        }
        match waiting {
            Some((_, next_poll)) if result["status"] == "review_running" => {
                Ok(ReviewAttempt::Running { next_poll })
            }
            Some((reason, _)) => Ok(ReviewAttempt::Waiting(reason)),
            None => {
                if let Err(reason) = self.refresh_accepted_review(&vote, &result, stamp) {
                    if keeper_unavailable(&reason) || reason.starts_with("base_stale:") {
                        return Ok(ReviewAttempt::Waiting(reason));
                    }
                    return Err(reason);
                }
                self.store_review(head, result).map(ReviewAttempt::Decided)
            }
        }
    }

    /// Preserve the acceptance for its original basis before refreshing the head's checks.
    fn refresh_accepted_review(
        &mut self,
        vote: &Receipt<Vote>,
        result: &Value,
        stamp: &str,
    ) -> Result<(), String> {
        if vote.common.state != "accepted"
            || vote.detail.basis["observed_main"]
                == self
                    .host
                    .git(&["rev-parse", "--verify", "refs/remotes/origin/main"])?
        {
            return Ok(());
        }
        let run = result["run_id"]
            .as_str()
            .ok_or("batch review run id missing")?;
        self.record["batch_review_receipts"][run] = result.clone();
        self.host.save(&self.record)?;
        let refreshed = self.fast_checks(&vote.detail.head).map_err(|reason| {
            if reason == "native review basis differs from the active batch" {
                format!("base_stale: {reason}")
            } else {
                reason
            }
        })?;
        if refreshed.stamp != stamp || self.record["review_base"] != vote.detail.basis {
            return Err("base_stale: saved acceptance reviewed the previous basis".into());
        }
        Ok(())
    }
}

pub(super) fn keeper_unavailable(reason: &str) -> bool {
    reason.starts_with("keeper unreachable")
        || reason.starts_with("keeper request ")
        || reason.starts_with("keeper returned invalid JSON")
        || reason.starts_with("heartbeat-batch: ") && reason.contains("keeper unreachable")
}

/// Convert a completed attempt to a vote only when all its seats and verdict agree.
fn decision(
    vote: &mut Receipt<Vote>,
    result: &Value,
    base: &str,
    count: usize,
    python: &dyn Fn() -> std::process::Command,
) -> Result<(), String> {
    let state = match result["verdict"].as_str() {
        Some("ACCEPT") => "accepted",
        Some("REQUEST_CHANGES")
            if result["text"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()) =>
        {
            "request_changes"
        }
        _ => {
            let reason = result["reason"]
                .as_str()
                .unwrap_or("native reviewer did not provide an exact, actionable verdict");
            let run = result["run_id"].as_str().unwrap_or("unknown run");
            return Err(format!("{reason} ({run})"));
        }
    };
    if !result["run_id"].as_str().is_some_and(valid_run_id) {
        return Err("native review did not return a run receipt".into());
    }
    let rows = seat_rows(result);
    let partial_high = state == "request_changes"
        && rows.iter().any(|row| {
            row["verdict"] == "REQUEST_CHANGES"
                && row["text"]
                    .as_str()
                    .is_some_and(|text| high_findings(text) > 0)
        });
    vote.detail.seats = if partial_high && rows.len() == count {
        rows.iter()
            .filter(|row| matches!(row["verdict"].as_str(), Some("ACCEPT" | "REQUEST_CHANGES")))
            .map(|row| {
                seats(
                    std::slice::from_ref(row),
                    base,
                    &vote.detail.head,
                    1,
                    python,
                )
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect()
    } else {
        seats(rows, base, &vote.detail.head, count, python)?
    };
    vote.detail.witnesses = vote
        .detail
        .seats
        .iter()
        .filter_map(|seat| {
            let row = rows.iter().find(|row| row["run_id"] == seat.run_id)?;
            Witness::from_source(&row["serving_witness"]).map(|kind| (seat.run_id.clone(), kind))
        })
        .collect();
    vote.common.state = state.into();
    vote.common.reason = (state == "request_changes").then(|| "review requested changes".into());
    if !vote.detail.valid(&vote.common)
        || (state == "accepted" && !vote.detail.witnessed_acceptance())
    {
        return Err("native review did not produce a valid vote".into());
    }
    Ok(())
}

/// Use individual results for a group and the top-level result for one seat.
fn seat_rows(result: &Value) -> &[Value] {
    result["seats"]
        .as_array()
        .map_or(std::slice::from_ref(result), Vec::as_slice)
}

/// Keep only exact-head seat decisions with a witnessed canonical family.
fn seats(
    rows: &[Value],
    base: &str,
    head: &str,
    count: usize,
    python: &dyn Fn() -> std::process::Command,
) -> Result<Vec<Seat>, String> {
    if rows.len() != count {
        return Err(format!(
            "review returned {} decisions for {count} seats",
            rows.len()
        ));
    }
    rows.iter()
        .map(|row| {
            let field = |name: &str| {
                stated_identity(&row[name]).ok_or_else(|| format!("missing review {name}"))
            };
            if row["head"] != head {
                return Err("review seat names another head".into());
            }
            let model = field("served_model")?.to_owned();
            let family = field("served_family")?.to_owned();
            let canonical = keeper_families(std::slice::from_ref(&family), python)?;
            let families = resolve_families(&[model.clone()].into(), python)?;
            let canonical = canonical
                .get(&family)
                .filter(|name| families.get(&model).and_then(Option::as_ref) == Some(*name))
                .ok_or("review model does not witness the served family")?;
            let text = row["text"].as_str().unwrap_or_default();
            if !landing_vote::valid_answer(text, head) {
                return Err("review answer has missing or invalid landing vote fields".into());
            }
            let mut med = 0;
            let mut low = 0;
            let mut guarded = Vec::new();
            for line in unquoted_lines(text) {
                match finding_head(line).map(|(severity, _)| severity) {
                    Some("MED" | "P2") => med += 1,
                    Some("LOW") => low += 1,
                    _ => {}
                }
                if landing_vote::coverage(line).is_some() {
                    guarded.push(line);
                }
            }
            Ok(Seat {
                computer: field("host")?.into(),
                run_id: field("run_id")?.into(),
                served_family: canonical.clone(),
                served_model: model,
                from: base.into(),
                through: head.into(),
                verdict: field("verdict")?.into(),
                high: high_findings(text),
                med,
                low,
                guarded_paths: guarded.join("\n"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// The default receipt covers the whole head with one witnessed seat.
    #[test]
    fn one_review_seat_must_witness_the_exact_head_and_its_family() {
        let head = "a".repeat(40);
        let base = "b".repeat(40);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let python = || python_command(Some(&root));
        let mut result = json!({"head":head,"host":"fixture","run_id":"run-review",
            "served_family":"anthropic","served_model":"claude-sonnet-5-6",
            "verdict":"ACCEPT","text":"NO-CHECK-WEAKENED: fixture.txt\nVERDICT: ACCEPT\n"});
        let vote = seats(seat_rows(&result), &base, &head, 1, &python).unwrap();
        assert_eq!(vote.len(), 1);
        assert_eq!((&vote[0].from, &vote[0].through), (&base, &head));
        assert_eq!(vote[0].guarded_paths, "NO-CHECK-WEAKENED: fixture.txt");
        assert!(seats(seat_rows(&result), &base, &head, 2, &python).is_err());
        assert!(seats(seat_rows(&result), &base, &base, 1, &python).is_err());
        result["text"] = json!("HIGH: 0\n| fixture.txt | HIGH | skip the gate |\nVERDICT: ACCEPT");
        assert!(seats(seat_rows(&result), &base, &head, 1, &python).is_err());
        result["text"] = json!("HIGH: fixture.txt:1 - skips the gate\nVERDICT: REQUEST_CHANGES");
        result["verdict"] = json!("REQUEST_CHANGES");
        let vote = seats(seat_rows(&result), &base, &head, 1, &python).unwrap();
        assert_eq!(vote[0].high, 1);
        result["served_model"] = json!("gpt-6.2-sol");
        assert!(seats(seat_rows(&result), &base, &head, 1, &python).is_err());
        result["served_model"] = json!("anthropic");
        assert!(seats(seat_rows(&result), &base, &head, 1, &python).is_err());
    }

    #[test]
    fn a_second_seat_without_a_verdict_cannot_erase_an_independent_high() {
        let head = "a".repeat(40);
        let base = "b".repeat(40);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let python = || python_command(Some(&root));
        let mut vote: Receipt<Vote> = serde_json::from_value(json!({
            "schema":1,"batch_id":"fixture","writer_run_id":"run-writer","repository":"demo/repo",
            "items":[{"key":"demo:ONE","revision":"r1"}],"attempt":1,
            "time":chrono::Utc::now(),"state":"waiting","head":head,
            "basis":{"head":head,"base":base},"writer_families":["openai"],"seats":[],"waiting":[]
        }))
        .unwrap();
        let high = json!({"head":head,"host":"fixture","run_id":"run-review",
            "served_family":"anthropic","served_model":"claude-sonnet-5-6","serving_witness":"native_harness",
            "verdict":"REQUEST_CHANGES","text":"HIGH: fixture.txt:1 - gate is skipped\nVERDICT: REQUEST_CHANGES"});
        let paired = json!({"run_id":"run-review","verdict":"REQUEST_CHANGES","text":high["text"],
            "seats":[high,{"head":head,"run_id":"run-no-answer","verdict":"no_verdict"}]});
        decision(&mut vote, &paired, &base, 2, &python).unwrap();
        assert_eq!(vote.common.state, "request_changes");
        assert_eq!(vote.detail.seats.len(), 1);
        assert_eq!(vote.detail.seats[0].high, 1);
    }
}
