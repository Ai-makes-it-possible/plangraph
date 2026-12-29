//! Publish the batch review step's decision before the runner checkpoints it.
#[path = "native_batch_steps_vote_seats.rs"]
mod seats;

use super::{Actions, Driver, Verdict};
use chrono::{TimeDelta, Utc};
use pg_worker_core::{
    run::chain_record::{self, Admission, Common, Receipt, Vote, WaitingSeat, VOTE_TOO_LARGE},
    writer_families::{python_command, writer_families},
};
use serde_json::{json, Value};

impl Actions {
    pub(super) fn vote_admission(&self) -> Result<Option<Common>, String> {
        let admission = chain_record::read::<Admission>(&self.host.state, &self.host.run_id);
        let admission = admission.map_err(|error| error.to_string())?.filter(|row| {
            super::super::batch_services::launch_owned(&row.detail)
                && row
                    .common
                    .repository
                    .eq_ignore_ascii_case(&self.services.repo)
                && row
                    .common
                    .items
                    .iter()
                    .map(|item| &item.key)
                    .eq(&self.items)
        });
        Ok(admission.map(|row| row.common))
    }

    pub(super) fn saved_vote(
        &self,
        head: &str,
        stamp: &str,
    ) -> Result<Option<(Value, Receipt<Vote>)>, String> {
        let saved = &self.record["batch_vote_review"];
        if saved["stamp"] != stamp || saved["vote"]["head"] != head || !saved["result"].is_object()
        {
            return Ok(None);
        }
        let vote =
            serde_json::from_value(saved["vote"].clone()).map_err(|error| error.to_string())?;
        Ok(Some((saved["result"].clone(), vote)))
    }

    pub(super) fn remember_vote(
        &mut self,
        stamp: &str,
        run: &Value,
        vote: &Receipt<Vote>,
    ) -> Result<(), String> {
        self.record["batch_vote_review"] = json!({"stamp":stamp,"result":run,"vote":vote});
        self.host.save(&self.record)
    }

    pub(super) fn draft_vote(
        &self,
        common: Common,
        head: &str,
        run: &Value,
        decision: Result<Verdict, &str>,
    ) -> Result<Receipt<Vote>, String> {
        let python = || {
            let mut command = python_command(self.host.python_src.as_deref());
            command.env("PATH", &self.host.tool_path);
            command
        };
        let families = writer_families(
            &self.host.cwd,
            &self.services.base,
            head,
            &[super::super::WRITER_MODEL],
            &python,
        )?;
        let mut vote = draft(
            common,
            head,
            &self.record["review_base"],
            families,
            run,
            decision,
        );
        vote.bound_vote(self.record["host"].as_str().unwrap_or_default())
            .map_err(|error| error.to_string())?;
        Ok(vote)
    }

    pub(super) fn publish_vote(&self, mut vote: Receipt<Vote>) -> Result<(), String> {
        let state = &self.host.state;
        vote.common.attempt = 1;
        if let Some(prior) = chain_record::read::<Vote>(state, &vote.common.writer_run_id)
            .map_err(|error| error.to_string())?
        {
            if prior.detail.head == vote.detail.head && prior.detail.basis == vote.detail.basis {
                for seat in &mut vote.detail.waiting {
                    if let Some(saved) = prior
                        .detail
                        .waiting
                        .iter()
                        .find(|saved| saved.seat == seat.seat && saved.reason == seat.reason)
                    {
                        seat.next_try = saved.next_try;
                    }
                }
            }
            let time = vote.common.time;
            vote.common.attempt = prior.common.attempt;
            vote.common.time = prior.common.time;
            if prior != vote {
                vote.common.attempt = prior.common.attempt.saturating_add(1);
                vote.common.time = time;
            }
        }
        chain_record::write(state, &vote).map_err(|error| error.to_string())?;
        if vote.common.reason.as_deref() == Some(VOTE_TOO_LARGE) {
            return Err(VOTE_TOO_LARGE.into());
        }
        Ok(())
    }
}

pub(super) fn draft(
    mut common: Common,
    head: &str,
    basis: &Value,
    writer_families: Vec<String>,
    run: &Value,
    decision: Result<Verdict, &str>,
) -> Receipt<Vote> {
    let waiting = run.get("vote_waiting_seats").and_then(Value::as_array);
    let (state, reason) = match decision {
        Ok(Verdict::Accept) => ("accepted", None),
        Ok(Verdict::RequestChanges) => ("refused", Some("review requested changes")),
        Err(_)
            if waiting.is_some()
                || matches!(
                    run["status"].as_str(),
                    Some("review_running" | "deferred_to_batch_seat")
                ) =>
        {
            ("waiting", Some("review pending"))
        }
        Err(error) => ("refused", Some(error)),
    };
    common.time = Utc::now();
    common.state = state.into();
    common.reason = reason.map(|fallback| safe_reason(run, fallback));
    let mut detail = Vote {
        head: head.into(),
        basis: basis.clone(),
        writer_families,
        seats: Vec::new(),
        waiting: Vec::new(),
        witnesses: Default::default(),
    };
    if state == "waiting" {
        let retry = common.time + TimeDelta::seconds(60);
        let next_try = run["expected_end"]
            .as_f64()
            .and_then(|end| chrono::DateTime::from_timestamp_millis((end * 1000.0).ceil() as i64))
            .filter(|end| *end > common.time)
            .map_or(retry, |end| end.min(retry));
        let ids = waiting.map_or(std::slice::from_ref(&run["run_id"]), Vec::as_slice);
        detail
            .waiting
            .extend(ids.iter().filter_map(seats::run_id).map(|id| {
                WaitingSeat {
                    seat: id.into(),
                    reason: common
                        .reason
                        .clone()
                        .unwrap_or_else(|| "review pending".into()),
                    next_try,
                }
            }));
    }
    seats::collect(&mut detail, run);
    Receipt { common, detail }
}

fn safe_reason(run: &Value, fallback: &str) -> String {
    let raw = run["reason"].as_str().unwrap_or(fallback);
    let redacted = pg_worker_core::redact::redacted_tail(raw, 1, 300);
    let reason = redacted.trim();
    if reason.is_empty() || reason.chars().any(char::is_control) {
        return "review step returned no usable decision".into();
    }
    reason.into()
}
