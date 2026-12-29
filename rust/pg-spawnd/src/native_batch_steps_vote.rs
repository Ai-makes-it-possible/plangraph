//! Publish a batch review receipt before the runner checkpoints its verdict.
use super::{valid_run_id, Actions, Driver};
use chrono::{TimeDelta, Utc};
use pg_worker_core::{
    review_split::unquoted_lines,
    review_text::landing_findings,
    run::chain_record::{self, Admission, Common, Receipt, Seat, Vote, WaitingSeat, Witness},
    writer_families::{keeper_family_table, python_command, writer_families},
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path, process::Command};

pub(super) const STALE_VOTE: &str =
    "base_stale: native review basis changed before vote publication";

impl Actions {
    pub(super) fn require_accepted_vote(&self, head: &str) -> Result<(), String> {
        if self.vote_admission()?.is_none() {
            return Ok(());
        }
        let vote = chain_record::read::<Vote>(&self.host.state, &self.host.run_id)
            .map_err(|error| error.to_string())?;
        if self.vote_basis_current(head)?
            && vote.is_some_and(|vote| {
                vote.common.state == "accepted" && vote.detail.basis == self.record["review_base"]
            })
        {
            return Ok(());
        }
        Err("accepted batch review vote is missing or stale".into())
    }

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

    pub(super) fn saved_vote_result(
        &self,
        head: &str,
        stamp: &str,
    ) -> Result<Option<Value>, String> {
        let saved = &self.record["batch_vote_review"];
        if saved["stamp"] == stamp
            && saved["vote"]["state"] != "waiting"
            && saved["vote"]["basis"] == self.record["review_base"]
            && self.vote_basis_current(head)?
        {
            return Ok(saved["run_id"]
                .as_str()
                .map(|id| self.record["batch_review_receipts"][id].clone()));
        }
        Ok(None)
    }

    pub(super) fn replay_vote(&self) -> Result<Receipt<Vote>, String> {
        let mut vote: Receipt<Vote> =
            serde_json::from_value(self.record["batch_vote_review"]["vote"].clone())
                .map_err(|error| error.to_string())?;
        vote.bound_vote(self.record["host"].as_str().unwrap_or_default())
            .map_err(|error| error.to_string())?;
        Ok(vote)
    }

    pub(super) fn vote_basis_current(&self, head: &str) -> Result<bool, String> {
        self.host
            .review_basis_current(&self.record["review_base"], head, &self.services.base)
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
        draft(
            common,
            &self.record["review_base"],
            families,
            result,
            &python,
            self.record["host"].as_str().unwrap_or_default(),
        )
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

fn draft(
    mut common: Common,
    basis: &Value,
    families: Vec<String>,
    result: &Value,
    python: &dyn Fn() -> Command,
    owner: &str,
) -> Result<Receipt<Vote>, String> {
    common.time = Utc::now();
    let mut vote = Receipt {
        common,
        detail: Vote {
            head: basis["head"]
                .as_str()
                .ok_or("review vote basis has no head")?
                .into(),
            basis: basis.clone(),
            writer_families: families,
            seats: Vec::new(),
            waiting: Vec::new(),
            witnesses: Default::default(),
        },
    };
    populate(&mut vote, result, python)?;
    vote.bound_vote(owner).map_err(|error| error.to_string())?;
    Ok(vote)
}

pub(super) fn publish(state: &Path, mut vote: Receipt<Vote>) -> Result<Common, String> {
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
        vote.common.attempt = prior.common.attempt;
        vote.common.time = prior.common.time;
        if prior != vote {
            vote.common.attempt = prior.common.attempt.saturating_add(1);
            vote.common.time = Utc::now();
        }
    } else {
        vote.common.attempt = 1;
    }
    chain_record::write(state, &vote).map_err(|error| error.to_string())?;
    Ok(vote.common)
}

/// Publish the current seats or result while the pending review lock is held.
pub(crate) fn publish_late(
    state: &Path,
    request: &Value,
    result: &mut Value,
) -> Result<(), String> {
    let Some(run) = id(&request["batch_writer"]) else {
        return Ok(());
    };
    let path = state.join("runs").join(run).join("record.json");
    let _guard = crate::writer_control::mutation_guard(&path)?;
    let record = crate::records::read_local_record(state, run)
        .map_err(|error| error.into_error_data().message.into_owned())?;
    let basis = &request["batch_basis"];
    let head = request["head"]
        .as_str()
        .ok_or("late batch review head missing")?;
    if record["final_head"] != head || &record["review_base"] != basis {
        return Ok(());
    }
    let Some(admission) = chain_record::read::<Admission>(state, run)
        .map_err(|error| error.to_string())?
        .filter(|row| super::super::batch_services::launch_owned(&row.detail))
    else {
        return Ok(());
    };
    let host = super::Host::from_request(&Value::Null, &record, path)?;
    let python = || {
        let mut command = python_command(request["python_src"].as_str().map(Path::new));
        command.env("PATH", &host.tool_path);
        command
    };
    let families = serde_json::from_value(request["writer_families"].clone())
        .map_err(|error| error.to_string())?;
    if result["verdict"] == "ACCEPT"
        && (host.git(&["rev-parse", "HEAD"])? != head
            || !host.review_basis_current(basis, head, &admission.detail.base_commit)?)
    {
        result["status"] = json!("base_stale");
        result["reason"] = json!(STALE_VOTE);
    }
    let vote = draft(
        admission.common,
        basis,
        families,
        result,
        &python,
        record["host"].as_str().unwrap_or_default(),
    )?;
    let published = publish(state, vote)?;
    if result["status"] == "review_running" {
        result["batch_vote_published"] = json!(true);
        result["reason"] = json!(published.reason);
    }
    Ok(())
}

fn refusal(vote: &mut Receipt<Vote>, reason: &str) {
    vote.common.state = "refused".into();
    vote.common.reason = Some(reason.into());
    vote.detail.waiting.clear();
}

fn reason(result: &Value, fallback: &str) -> String {
    let raw = result["reason"].as_str().unwrap_or(fallback);
    let redacted = pg_worker_core::redact::redacted_tail(raw, 1, 300);
    let reason = redacted.trim();
    match reason {
        "" => fallback.into(),
        _ if reason.chars().any(char::is_control) => fallback.into(),
        _ => reason.into(),
    }
}

fn wait<'a>(
    vote: &mut Receipt<Vote>,
    seats: impl Iterator<Item = &'a str>,
    reason: &str,
    deadline: &Value,
) {
    vote.common.state = "waiting".into();
    vote.common.reason = Some(reason.into());
    let next_try = vote.common.time + TimeDelta::seconds(60);
    let next_try = deadline
        .as_f64()
        .and_then(|end| chrono::DateTime::from_timestamp_millis((end * 1000.0).ceil() as i64))
        .filter(|end| *end > vote.common.time)
        .map_or(next_try, |end| end.min(next_try));
    vote.detail.waiting.extend(seats.map(|seat| WaitingSeat {
        seat: seat.into(),
        reason: reason.into(),
        next_try,
    }));
}

pub(super) fn populate(
    vote: &mut Receipt<Vote>,
    result: &Value,
    python: &dyn Fn() -> Command,
) -> Result<(), String> {
    if result["head"] != vote.detail.head {
        refusal(vote, "native review returned another head");
        return Ok(());
    }
    if let Some(status @ ("review_running" | "deferred_to_batch_seat" | "base_stale")) =
        result["status"].as_str()
    {
        let reason = reason(result, status);
        let seats = result["seat_run_ids"]
            .as_array()
            .map_or(std::slice::from_ref(&result["run_id"]), Vec::as_slice);
        wait(
            vote,
            seats.iter().filter_map(id),
            &reason,
            &result["expected_end"],
        );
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
            from: base(&vote.detail.basis["diff_base"]),
            through: vote.detail.head.clone(),
            verdict: "unwitnessed".into(),
            ..Seat::default()
        };
        if let Some(checked) = row.get("checked_seat") {
            match fill_seat(&mut seat, vote, row, checked, python)? {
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
                std::iter::once(id),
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
        refusal(vote, &self::reason(result, reason));
    }
    Ok(())
}

/// Bind the answer to the comparison the existing native driver evaluated.
fn fill_seat(
    seat: &mut Seat,
    vote: &Receipt<Vote>,
    row: &Value,
    checked: &Value,
    python: &dyn Fn() -> Command,
) -> Result<Result<Witness, &'static str>, String> {
    let basis_key = if checked["part"].is_null() {
        "diff_base"
    } else {
        "base"
    };
    // The verified answer was evaluated against this seat's own head and owner.
    if checked["base"] != vote.detail.basis[basis_key] {
        return Ok(Err("checked review differs from the saved basis"));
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
    if row["verdict"] != checked_verdict {
        return Ok(Err("checked review answer contradicts the saved decision"));
    }
    // The checked-result loader already bound the part to this head, base and patch.
    let Ok(part) = serde_json::from_value(checked["part"].clone()) else {
        return Ok(Err("checked review part identity is incomplete"));
    };
    seat.part = part;
    seat.from = base(&checked["base"]);
    seat.served_family = canonical.clone();
    seat.served_model = model;
    seat.verdict = checked_verdict.into();
    (_, [seat.high, seat.med, seat.low]) = landing_findings(answer);
    seat.guarded_paths = unquoted_lines(answer)
        .filter(|line| chain_record::vote_coverage(line))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Ok(witness))
}

fn id(value: &Value) -> Option<&str> {
    value.as_str().filter(|id| valid_run_id(id))
}

fn base(value: &Value) -> String {
    value.as_str().unwrap_or_default().into()
}
