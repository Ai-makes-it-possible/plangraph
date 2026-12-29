//! Publish a batch review receipt before the runner checkpoints its verdict.
use super::{valid_run_id, Actions, Driver};
use chrono::{TimeDelta, Utc};
use pg_worker_core::{
    review_split::unquoted_lines,
    review_text::finding_head,
    run::chain_record::{self, Admission, Common, Receipt, Seat, Vote, WaitingSeat, Witness},
    writer_families::{keeper_family_table, python_command, writer_families},
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, process::Command};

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

    pub(super) fn saved_vote_result(&self, head: &str, stamp: &str) -> Option<Value> {
        let saved = &self.record["batch_vote_review"];
        let run = saved["run_id"].as_str()?;
        (saved["stamp"] == stamp
            && saved["vote"]["head"] == head
            && saved["vote"]["basis"] == self.record["review_base"])
            .then(|| self.record["batch_review_receipts"][run].clone())
    }

    pub(super) fn draft_vote(
        &self,
        common: Common,
        head: &str,
        result: &Value,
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
        let mut common = common;
        common.time = Utc::now();
        let mut vote = Receipt {
            common,
            detail: Vote {
                head: head.into(),
                basis: self.record["review_base"].clone(),
                writer_families: families,
                seats: Vec::new(),
                waiting: Vec::new(),
                witnesses: Default::default(),
            },
        };
        populate(&mut vote, result, &python, |row| {
            let record =
                crate::records::read_local_record(&self.host.state, row["run_id"].as_str()?)
                    .ok()?;
            if !crate::checked_run_result::requires_checked(&record) {
                return None;
            }
            let checked = crate::result_owner::review_result(&self.host.state, &record).ok()?;
            Some((record, checked))
        })?;
        Ok(vote)
    }

    pub(super) fn publish_vote(&self, mut vote: Receipt<Vote>) -> Result<(), String> {
        let state = &self.host.state;
        let prior = chain_record::read::<Vote>(state, &self.host.run_id)
            .map_err(|error| error.to_string())?;
        if let Some(prior) = prior {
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
                // Retain an earlier dissent if a later answer for this basis contradicts it.
                if vote.common.state != "refused"
                    && prior.common.state == "refused"
                    && prior
                        .detail
                        .seats
                        .iter()
                        .any(|seat| seat.high > 0 || seat.verdict == "REQUEST_CHANGES")
                {
                    vote = prior.clone();
                }
            }
            if prior.detail == vote.detail
                && prior.common.state == vote.common.state
                && prior.common.reason == vote.common.reason
            {
                // Also completes a lifecycle notification interrupted after atomic publication.
                return chain_record::write(state, &prior).map_err(|error| error.to_string());
            }
            vote.common.attempt = prior.common.attempt.saturating_add(1);
        } else {
            vote.common.attempt = 1;
        }
        vote.common.time = Utc::now();
        chain_record::write(state, &vote).map_err(|error| error.to_string())
    }

    pub(super) fn remember_vote(
        &mut self,
        id: &str,
        stamp: &str,
        run: &Value,
        vote: &Receipt<Vote>,
    ) -> Result<(), String> {
        self.record["batch_review_receipts"][id] = run.clone();
        self.record["batch_vote_review"] = json!({"run_id":id,"stamp":stamp,"vote":vote});
        self.host.save(&self.record)
    }
}

fn refusal(vote: &mut Receipt<Vote>, reason: &str) {
    vote.common.state = "refused".into();
    vote.common.reason = Some(reason.into());
    vote.detail.waiting.clear();
}

fn wait(vote: &mut Receipt<Vote>, seat: &str, reason: &str, deadline: &Value) {
    vote.common.state = "waiting".into();
    vote.common.reason = Some(reason.into());
    let next_try = vote.common.time + TimeDelta::seconds(60);
    let next_try = deadline
        .as_f64()
        .and_then(|end| chrono::DateTime::from_timestamp_millis((end * 1000.0).ceil() as i64))
        .filter(|end| *end > vote.common.time)
        .map_or(next_try, |end| end.min(next_try));
    vote.detail.waiting.push(WaitingSeat {
        seat: seat.into(),
        reason: reason.into(),
        next_try,
    });
}

pub(super) fn populate(
    vote: &mut Receipt<Vote>,
    result: &Value,
    python: &dyn Fn() -> Command,
    mut checked_result: impl FnMut(&Value) -> Option<(Value, Value)>,
) -> Result<(), String> {
    if result["head"] != vote.detail.head {
        refusal(vote, "native review returned another head");
        return Ok(());
    }
    if let Some(status @ ("review_running" | "deferred_to_batch_seat" | "base_stale")) =
        result["status"].as_str()
    {
        let reason = result["reason"].as_str().unwrap_or(status);
        let reason = pg_worker_core::redact::redacted_tail(reason, 1, 300);
        let reason = reason.trim();
        let reason = if reason.is_empty() || reason.chars().any(char::is_control) {
            status
        } else {
            reason
        };
        let fallback = json!("review");
        let primary = if id(&result["run_id"]).is_some() {
            &result["run_id"]
        } else {
            &fallback
        };
        let seats = result["seat_run_ids"]
            .as_array()
            .map_or(std::slice::from_ref(primary), Vec::as_slice);
        for seat in seats.iter().filter_map(id) {
            wait(vote, seat, reason, &result["expected_end"]);
        }
        return Ok(());
    }
    let mut refused = match result["verdict"].as_str() {
        Some("ACCEPT") => None,
        Some("REQUEST_CHANGES") => Some("review requested changes"),
        _ => Some("native reviewer refused or did not supply a verdict"),
    };
    let rows = result["seats"]
        .as_array()
        .map_or(std::slice::from_ref(result), Vec::as_slice);
    let mut ids = BTreeSet::new();
    vote.common.state = "accepted".into();
    vote.common.reason = None;
    for row in rows {
        let Some(id) = id(&row["run_id"]) else {
            refused.get_or_insert("native review did not return a run receipt");
            continue;
        };
        if row["head"] != vote.detail.head || !ids.insert(id) {
            refused.get_or_insert("review seat is duplicated or names another head");
            continue;
        }
        let mut seat = Seat {
            computer: pg_worker_core::review_text::stated_identity(&row["host"])
                .unwrap_or("unwitnessed")
                .into(),
            run_id: id.into(),
            served_family: "unwitnessed".into(),
            served_model: "unwitnessed".into(),
            from: vote.detail.basis["diff_base"]
                .as_str()
                .unwrap_or_default()
                .into(),
            through: vote.detail.head.clone(),
            verdict: "unwitnessed".into(),
            high: 0,
            med: 0,
            low: 0,
            guarded_paths: String::new(),
        };
        if let Some((record, checked)) = checked_result(row) {
            match fill_seat(&mut seat, vote, row, &record, &checked, python)? {
                Ok(witness) => {
                    if vote.detail.writer_families.contains(&seat.served_family) {
                        refused.get_or_insert("review seat served a writer family");
                    } else if seat.high > 0 || seat.verdict == "REQUEST_CHANGES" {
                        refused.get_or_insert("checked review requested changes or reports a HIGH");
                    }
                    vote.detail.witnesses.insert(id.into(), witness);
                }
                Err(reason) => {
                    refused.get_or_insert(reason);
                }
            }
        } else {
            wait(
                vote,
                id,
                "review seat has no checked serving witness",
                &Value::Null,
            );
        }
        vote.detail.seats.push(seat);
    }
    if vote.detail.seats.is_empty() {
        refused.get_or_insert("native review did not return a usable seat");
    }
    if let Some(reason) = refused {
        refusal(vote, reason);
    }
    Ok(())
}

/// Bind the answer to the comparison the existing native driver evaluated.
fn fill_seat(
    seat: &mut Seat,
    vote: &Receipt<Vote>,
    row: &Value,
    record: &Value,
    checked: &Value,
    python: &dyn Fn() -> Command,
) -> Result<Result<Witness, &'static str>, String> {
    let base = if checked["part"].is_null() {
        "diff_base"
    } else {
        "base"
    };
    if checked["base"] != vote.detail.basis[base]
        || checked["head"] != vote.detail.head
        || checked["run_id"] != seat.run_id
        || checked["owner"] != seat.computer
    {
        return Ok(Err(
            "checked review differs from the saved head, basis or owner",
        ));
    }
    let proof = &checked["witness"];
    let Some(witness) = Witness::from_source(&proof["kind"]) else {
        return Ok(Err("checked review has no serving witness"));
    };
    let family = proof["family"].as_str().unwrap_or_default().to_owned();
    let model = proof["model"].as_str().unwrap_or_default().to_owned();
    let table = keeper_family_table(&[family.clone(), model.clone()], python)?;
    let Some(canonical) = table.canonical.get(&family).filter(|family| {
        table.registered.contains(*family) && table.canonical.get(&model) == Some(*family)
    }) else {
        return Ok(Err("checked review model does not match its served family"));
    };
    let answer = checked["answer"].as_str().unwrap_or_default();
    let checked_verdict = match checked["verdict"].as_str() {
        Some("PASS") => "ACCEPT",
        Some("REQUEST_CHANGES" | "FAIL") => "REQUEST_CHANGES",
        _ => return Ok(Err("checked review answer has no verdict")),
    };
    let normalized = crate::review_artifacts::with_sandbox_test_status(record, answer.to_owned());
    let evaluated = row["text"].as_str().unwrap_or_default();
    let without_default_tests =
        evaluated.strip_prefix("TESTS: none: reviewer supplied no test result\n");
    if row["verdict"] != checked_verdict
        || (evaluated != normalized && without_default_tests != Some(normalized.as_str()))
    {
        return Ok(Err("checked review answer contradicts the saved decision"));
    }
    seat.from = checked["base"].as_str().unwrap_or_default().into();
    seat.served_family = canonical.clone();
    seat.served_model = model;
    seat.verdict = checked_verdict.into();
    for line in unquoted_lines(answer) {
        let column = line
            .split('|')
            .map(str::trim)
            .find(|cell| ["HIGH", "MED", "LOW"].contains(cell));
        match column.or_else(|| finding_head(line).map(|(level, _)| level)) {
            Some("HIGH" | "P1") => seat.high += 1,
            Some("MED" | "P2") => seat.med += 1,
            Some("LOW") => seat.low += 1,
            _ => {}
        }
    }
    seat.guarded_paths = unquoted_lines(answer)
        .filter(|line| chain_record::vote_coverage(line))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Ok(witness))
}

fn id(value: &Value) -> Option<&str> {
    value.as_str().filter(|id| valid_run_id(id))
}
