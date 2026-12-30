//! Publish the native batch's whole-range acceptance from local review records.
use super::{native_writer, stage, Actions, Review, Verdict};
use crate::native_writer::Driver;
use crate::native_writer_host::{review, review_group};
use pg_worker_core::{
    review_split::{unquoted_lines, SeatVerdict},
    review_text::{completed_seat_verdict, finding_head, stated_identity},
    run::{
        chain_record::{self, Admission, Receipt, Seat, Step, Vote},
        record::{run_dir, valid_run_id},
        record_file, review_signal,
    },
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, path::Path};

impl Actions {
    /// Continue the review after the existing lease check.
    pub(super) fn review_claimed(&mut self, head: &str, stamp: &str) -> Result<Review, String> {
        self.clean_head(Some(head))?;
        self.stamp(head, Some(stamp))?;
        let run = self.review_run(head, stamp)?;
        self.record_review_result(head, run)
    }

    /// Save the native decision before publishing any queue-facing proof of it.
    fn record_review_result(&mut self, head: &str, run: Value) -> Result<Review, String> {
        let id = run["run_id"]
            .as_str()
            .filter(|id| valid_run_id(id))
            .ok_or("native review did not return a run receipt")?
            .to_owned();
        if run["head"] != head {
            return Err("native review returned another head".into());
        }
        let verdict = match run["verdict"].as_str() {
            Some("ACCEPT") => Verdict::Accept,
            Some("REQUEST_CHANGES")
                if run["text"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty()) =>
            {
                Verdict::RequestChanges
            }
            _ => return Err("native reviewer did not provide an exact, actionable verdict".into()),
        };
        self.record["batch_review_receipts"][&id] = run.clone();
        if matches!(verdict, Verdict::RequestChanges) {
            let text = run["text"].as_str().ok_or("missing review findings")?;
            native_writer::rounds::observe(
                &mut self.host,
                &mut self.record,
                head,
                "review_finding",
                native_writer::high_med(text),
                text,
            )?;
        }
        let vote = if matches!(verdict, Verdict::Accept) && self.services.uses_launcher_admission()
        {
            match self.queue_vote(head, &run) {
                Ok(vote) => {
                    self.record["batch_vote_refusal"] = Value::Null;
                    Some(vote)
                }
                Err(reason) => {
                    self.record["batch_vote_refusal"] = json!({"head": head, "reason": reason});
                    None
                }
            }
        } else {
            None
        };
        self.save_review(run, verdict);
        stage::reached(&mut self.record, stage::Reached::Reviewed, head);
        self.host.save(&self.record)?;
        if let Some(vote) = vote {
            write_vote(&self.host.state, vote)?;
        }
        Ok(Review {
            verdict,
            review: id,
        })
    }

    pub(super) fn queue_vote(&self, head: &str, accepted: &Value) -> Result<Receipt<Vote>, String> {
        let state = &self.host.state;
        let writer = &self.host.run_id;
        let owned = chain_record::owned(state, writer, false);
        let admitted = Receipt::<Admission>::deserialize(
            owned
                .get(Admission::FILE)
                .ok_or("local launcher admission missing")?,
        )
        .map_err(|error| error.to_string())?;
        if admitted.common.state != "admitted"
            || !super::super::batch_services::launch_owned(&admitted.detail)
            || writer != &self.services.run_id
            || admitted.common.repository != self.services.repo
            || admitted.detail.base_commit != self.services.base
            || !admitted
                .common
                .items
                .iter()
                .map(|item| &item.key)
                .eq(&self.items)
        {
            return Err("launcher admission differs from the batch review".into());
        }

        let basis = &self.record["review_base"];
        let base = &admitted.detail.base_commit;
        let checks = &self.record["fast_checks"];
        if head == base.as_str()
            || self.record["final_head"] != head
            || basis["head"] != head
            || basis["base"] != *base
            || basis["diff_base"] != *base
            || checks["head"] != head
            || checks["status"] != "passed"
            || checks["review_base"] != *basis
        {
            return Err("batch vote requires fast checks and a whole-range review basis".into());
        }

        // The native group decision has already checked the review route and all writer
        // families. Use the served witnesses of that group, never its assigned families.
        if !accepted["review_parts_receipt"].is_null() {
            return Err("batch vote requires whole-review seats".into());
        }
        let ids = review_group::run_ids(accepted)?;
        if accepted["seat_run_ids"] != json!(ids) || accepted["run_id"] != ids[0] {
            return Err("accepted review group changed its seat roster".into());
        }
        let seats = review_group::seats(accepted)?
            .iter()
            .zip(ids)
            .map(|(seat, id)| read_seat(state, writer, basis, seat, id))
            .collect::<Result<Vec<_>, _>>()?;

        let mut common = admitted.common;
        common.state = "accepted".into();
        common.reason = None;
        common.time = chrono::Utc::now();
        common.attempt = 1;
        let detail = Vote {
            head: head.into(),
            basis: basis.clone(),
            seats,
            waiting: Vec::new(),
        };
        Ok(Receipt { common, detail })
    }
}

fn read_seat(
    state: &Path,
    writer: &str,
    basis: &Value,
    accepted: &Value,
    id: String,
) -> Result<Seat, String> {
    let dir = run_dir(state, &id).map_err(|error| error.to_string())?;
    if dir.parent().is_some_and(Path::is_symlink)
        || !fs::symlink_metadata(&dir).is_ok_and(|metadata| metadata.is_dir())
    {
        return Err("review run directory is unavailable locally".into());
    }
    let row = record_file::read_json(&dir.join("record.json"))
        .map_err(|_| "local review seat record is unreadable")?;
    let computer = row["host"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .ok_or("review seat has no recorded computer")?;
    let family =
        stated_identity(&row["served_family"]).ok_or("review seat has no witnessed family")?;
    let (Some(head), Some(base)) = (basis["head"].as_str(), basis["diff_base"].as_str()) else {
        return Err("review basis is missing its range".into());
    };
    if row["run_id"] != id
        || row["role"] != "review"
        || row["native_writer_run"] != writer
        || row["head_sha"] != head
        || row["review_base"] != *basis
        || !row["review_group"].is_null()
        || !row["review_shadow_for"].is_null()
        || review_signal::is_origin_copy(&row)
        || row.get("fetched_from").is_some()
        || accepted["verdict"] != "ACCEPT"
        || accepted["head"] != head
        || accepted["host"] != computer
        || accepted["served_family"] != family
        || accepted["leg"] != row["chosen_leg"]["id"]
    {
        return Err("local seat does not match the accepted whole-range review".into());
    }
    let answer = review::review_run_text(state, &row)?;
    if completed_seat_verdict(&row, &answer).map(|decision| decision.verdict())
        != Some(SeatVerdict::Pass)
    {
        return Err("local seat has no completed acceptance".into());
    }

    let mut counts = [0; 3];
    let mut guarded_paths = Vec::new();
    for line in unquoted_lines(&answer) {
        match finding_head(line).map(|(level, _)| level) {
            Some("HIGH" | "P1") => counts[0] += 1,
            Some("MED" | "P2") => counts[1] += 1,
            Some("LOW") => counts[2] += 1,
            _ => {}
        }
        if let Some(paths) = line.trim().strip_prefix("NO-CHECK-WEAKENED:") {
            guarded_paths.push(paths.trim());
        }
    }
    let [high, med, low] = counts;
    if high != 0 {
        return Err("local acceptance contains a HIGH finding".into());
    }
    Ok(Seat {
        computer: computer.into(),
        run_id: id,
        served_family: family.into(),
        from: base.into(),
        through: head.into(),
        verdict: "ACCEPT".into(),
        high,
        med,
        low,
        guarded_paths: guarded_paths.join("\n"),
    })
}

fn write_vote(state: &Path, mut vote: Receipt<Vote>) -> Result<(), String> {
    let run = &vote.common.writer_run_id;
    if let Some(previous) = chain_record::read::<Vote>(state, run).map_err(|e| e.to_string())? {
        let owned = chain_record::owned(state, run, false);
        let local = owned
            .get(Vote::FILE)
            .and_then(|row| Receipt::<Vote>::deserialize(row).ok());
        if local.as_ref() != Some(&previous)
            || previous.common.repository != vote.common.repository
            || previous.common.batch_id != vote.common.batch_id
            || previous.common.items != vote.common.items
        {
            return Err("previous vote has different ownership or admission".into());
        }
        if previous.common.state == vote.common.state && previous.detail == vote.detail {
            return chain_record::write(state, &previous).map_err(|e| e.to_string());
        }
        vote.common.attempt = previous
            .common
            .attempt
            .checked_add(1)
            .ok_or("vote attempts exhausted")?;
    }
    chain_record::write(state, &vote).map_err(|e| e.to_string())
}

#[cfg(all(test, unix))]
#[path = "native_batch_vote_tests.rs"]
mod tests;
