//! Publish the writer handover only from a saved, successful train join.
use super::Actions;
use chrono::{DateTime, Utc};
use pg_worker_core::{
    batch_steps::{BatchSteps, ResultOf, Step as BatchStep, Verdict},
    run::chain_record::{self, Admission, Landing, Receipt, Step, Vote},
};
use serde::Deserialize;

impl Actions {
    pub(super) fn publish_handover(&self, steps: &BatchSteps) -> Result<(), String> {
        steps.validate()?;
        let row = steps.rows.last().ok_or("train join checkpoint missing")?;
        let BatchStep::TrainJoin {
            head,
            pr,
            result: ResultOf::Completed { .. },
            ..
        } = &row.step
        else {
            return Err("handover requires a completed train join checkpoint".into());
        };
        if steps.repo != self.services.repo
            || steps.batch_key != self.services.batch
            || self.record["final_head"] != *head
        {
            return Err("train join checkpoint differs from the admitted writer head".into());
        }
        // The step contract binds the successful push, green run and attempt to the
        // terminal join. The runner only saves that join after the pinned provider echoes it.
        let review = steps
            .rows
            .iter()
            .find_map(|row| match &row.step {
                BatchStep::Push {
                    review,
                    result: ResultOf::Completed { .. },
                    ..
                } => Some(review),
                _ => None,
            })
            .ok_or("handover requires a completed push checkpoint")?;

        let state = &self.host.state;
        let run = &self.host.run_id;
        let owned = chain_record::owned(state, run, false);
        let admission = Receipt::<Admission>::deserialize(
            owned
                .get(Admission::FILE)
                .ok_or("local launcher admission missing")?,
        )
        .map_err(|error| error.to_string())?;
        let vote = Receipt::<Vote>::deserialize(
            owned.get(Vote::FILE).ok_or("local accepted vote missing")?,
        )
        .map_err(|error| error.to_string())?;
        if vote.common.state != "accepted"
            || vote.common.time.timestamp_millis() > row.stage.started_at_ms
            || vote.detail.head != *head
        {
            return Err("saved vote does not precede the train join for this head".into());
        }
        let joined = DateTime::<Utc>::from_timestamp_millis(row.stage.ended_at_ms)
            .ok_or("invalid train join time")?;
        let time = joined.max(vote.common.time);
        let mut common = admission.common.clone();
        common.time = time;
        common.attempt = 1;
        common.state = "handed over".into();
        common.reason = None;
        let landing = Receipt {
            common,
            detail: Landing {
                number: *pr,
                reviewed_head: head.clone(),
                merge_run_id: None,
                merge_commit: None,
                merge_time: None,
                since: time,
            },
        };
        let existing =
            chain_record::read::<Landing>(state, run).map_err(|error| error.to_string())?;
        if let Some(previous) = &existing {
            let local = owned
                .get(Landing::FILE)
                .and_then(|value| Receipt::<Landing>::deserialize(value).ok());
            if local.as_ref() != Some(previous) || previous != &landing {
                return Err("existing handover conflicts with the saved train join".into());
            }
        }
        if admission.common.state == "released" && existing.is_some() {
            return Ok(());
        }
        let accepted = self.load_review(head, review, Verdict::Accept)?;
        let mut checked = self.queue_vote(head, &accepted)?;
        // A reconstructed vote has a fresh timestamp and initial attempt. Compare the
        // evidence and admission bindings to the vote that was actually saved.
        checked.common.time = vote.common.time;
        checked.common.attempt = vote.common.attempt;
        if checked != vote {
            return Err("saved vote differs from the accepted review at handover".into());
        }
        chain_record::write(state, &landing).map_err(|error| error.to_string())
    }
}
