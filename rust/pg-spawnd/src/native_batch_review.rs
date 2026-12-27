//! Publish the native batch's review result against its saved write receipt.
use super::{Actions, Driver, StepActions};
use pg_spawnd::step_runner::ReviewAttempt;
use pg_worker_core::{
    review_split::{key_tail, needs_review_parts, unquoted_lines},
    review_text::{finding_head, stated_identity},
    run::chain_record::{self, Receipt, Seat, Vote, VoteEvidence, WaitingSeat, Witness, Write},
    writer_families::{keeper_family_table, python_command, writer_families},
};
use serde_json::{json, Value};

impl Actions {
    /// Resume the admitted head using the write receipt and the existing seat transport.
    pub(super) fn batch_review(
        &mut self,
        head: &str,
        stamp: &str,
    ) -> Result<ReviewAttempt, String> {
        self.clean_head(Some(head))?;
        self.stamp(head, Some(stamp))?;
        let repos = crate::prompt::repos();
        let registered =
            crate::checked_run_result::repository_in(&Value::Null, &self.host.repo, &repos)
                .and_then(|id| pg_worker_core::lane_repo::parse(&repos[&id].remote));
        let origin = pg_worker_core::lane_repo::destination(&self.host.repo, "origin")?;
        if registered.as_ref() != Some(&origin) || origin.path != self.services.repo {
            return Err("review repository is not configured".into());
        }
        if needs_review_parts(&self.host.cwd, &self.services.base, head)? {
            return self.review(head, stamp).map(ReviewAttempt::Decided);
        }
        self.renew()?;
        let state = self.host.state.clone();
        let run = &self.host.run_id;
        let write = chain_record::read_bound::<Write>(&state, run, None)
            .map_err(|error| error.to_string())?
            .filter(|row| {
                row.common.state == "checked"
                    && row.common.repository == self.services.repo
                    && row
                        .common
                        .items
                        .iter()
                        .map(|item| &item.key)
                        .eq(&self.items)
                    && row.detail.head == head
                    && row.detail.basis == self.record["review_base"]
                    && row.detail.basis["diff_base"] == self.services.base
                    && row.detail.check_stamp == stamp
                    && !row.detail.saved_step.is_empty()
            })
            .ok_or("review requires write.json for the admitted head and check stamp")?;
        let previous = chain_record::read_bound::<VoteEvidence>(&state, run, None)
            .map_err(|error| error.to_string())?;
        let stale = previous.as_ref().is_some_and(|row| {
            row.detail.vote.head == head
                && row.common.state == "waiting"
                && row
                    .common
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with("base_stale:"))
        });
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
        let result = match stale.then(|| self.fast_checks(head)).transpose() {
            Err(reason) if reason == "native review basis differs from the active batch" => {
                json!({"head":head,"status":"base_stale","reason":"base_stale: review basis is still moving"})
            }
            Err(reason) => return Err(reason),
            Ok(_) => {
                self.stamp(head, Some(stamp))?;
                self.host.review_run_with_families(
                    head,
                    self.previous_review.as_ref(),
                    Some(&families),
                )?
            }
        };
        if result["head"] != head {
            return Err("native review returned another head".into());
        }
        let mut vote = Receipt {
            common: write.common,
            detail: VoteEvidence {
                vote: Vote {
                    head: head.into(),
                    basis: self.record["review_base"].clone(),
                    writer_families: families,
                    seats: Vec::new(),
                    waiting: Vec::new(),
                },
                witnesses: Default::default(),
            },
        };
        let waiting = match result["status"].as_str() {
            Some("base_stale" | "review_running" | "deferred_to_batch_seat") => {
                let reason = result["reason"]
                    .as_str()
                    .unwrap_or("no eligible review seat");
                vote.common.state = "waiting".into();
                vote.common.reason = Some(reason.into());
                let seat = result["run_id"].as_str().unwrap_or("review");
                let now = chrono::Utc::now();
                let next_try = previous
                    .as_ref()
                    .filter(|row| row.detail.vote.head == head)
                    .and_then(|row| row.detail.vote.waiting.first())
                    .filter(|wait| {
                        wait.seat == seat && wait.reason == reason && wait.next_try > now
                    })
                    .map_or(now + chrono::TimeDelta::seconds(60), |wait| wait.next_try);
                vote.detail.vote.waiting.push(WaitingSeat {
                    seat: seat.into(),
                    reason: reason.into(),
                    next_try,
                });
                Some(reason.to_owned())
            }
            _ => {
                let count = if self.record["batch_review_pair"] == true {
                    2
                } else {
                    1
                };
                let rows = seat_rows(&result);
                vote.detail.vote.seats =
                    seats(rows, &self.services.base, head, count, &trusted_python)?;
                vote.detail.witnesses = vote
                    .detail
                    .vote
                    .seats
                    .iter()
                    .zip(rows)
                    .filter_map(|(seat, row)| {
                        Witness::from_source(&row["serving_witness"])
                            .map(|kind| (seat.run_id.clone(), kind))
                    })
                    .collect();
                let accepted = result["verdict"] == "ACCEPT";
                vote.common.state = if accepted {
                    "accepted"
                } else {
                    "request_changes"
                }
                .into();
                vote.common.reason = (!accepted).then(|| "review requested changes".into());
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
            Some(reason) => Ok(ReviewAttempt::Waiting(reason)),
            None => self.store_review(head, result).map(ReviewAttempt::Decided),
        }
    }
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
            let table = keeper_family_table(&[family.clone(), model.clone()], python)?;
            let canonical = table
                .canonical
                .get(&family)
                .filter(|name| {
                    table.registered.contains(*name) && table.canonical.get(&model) == Some(*name)
                })
                .ok_or("review model does not witness the served family")?;
            let mut counts = [0_u64; 3];
            let mut guarded = Vec::new();
            for line in unquoted_lines(row["text"].as_str().unwrap_or_default()) {
                match finding_head(line).map(|(severity, _)| severity) {
                    Some("HIGH" | "P1") => counts[0] += 1,
                    Some("MED" | "P2") => counts[1] += 1,
                    Some("LOW") => counts[2] += 1,
                    _ => {}
                }
                if ["NO-CHECK-WEAKENED", "PLANNED-ADDITION"]
                    .iter()
                    .any(|label| key_tail(line, label).is_some())
                {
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
                high: counts[0],
                med: counts[1],
                low: counts[2],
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
            "verdict":"ACCEPT","text":"NO-CHECK-WEAKENED: fixture.txt\n"});
        let vote = seats(seat_rows(&result), &base, &head, 1, &python).unwrap();
        assert_eq!(vote.len(), 1);
        assert_eq!((&vote[0].from, &vote[0].through), (&base, &head));
        assert_eq!(vote[0].guarded_paths, "NO-CHECK-WEAKENED: fixture.txt");
        assert!(seats(seat_rows(&result), &base, &head, 2, &python).is_err());
        assert!(seats(seat_rows(&result), &base, &base, 1, &python).is_err());
        result["served_model"] = json!("gpt-6.2-sol");
        assert!(seats(seat_rows(&result), &base, &head, 1, &python).is_err());
    }
}
