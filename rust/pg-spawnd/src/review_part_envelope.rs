//! Join the saved seats of one split review into the envelope its consumers read.
use super::{inspect_read, state_file::Saved, stop::Refused};
use crate::{
    review_part_scope::ScopePlan,
    review_split::{aggregate_group_seats, SeatVerdict},
};
use serde_json::{json, Value};
use std::path::Path;

/// The stored proof that covers one part, if this review reuses one.
pub(super) fn reused_at<'a>(reused: &[&'a Value], index: usize) -> Option<&'a Value> {
    reused
        .iter()
        .find(|proof| proof["index"] == json!(index + 1usize))
        .map(|proof| &proof["record"])
}

/// One dispatched seat group at the end of an executor call.
pub(super) struct Group<'a> {
    pub(super) state: &'a Path,
    pub(super) id: &'a str,
    pub(super) scopes: &'a ScopePlan,
    pub(super) manifest_digest: &'a str,
    pub(super) saved: &'a Saved,
    pub(super) reused: Vec<&'a Value>,
    pub(super) dry: bool,
    pub(super) waiting_for_slots: bool,
    /// The early end of the split review. No verdict passes after it.
    pub(super) stopped: Option<String>,
    /// Why no later call can finish this group.
    pub(super) ended: Option<String>,
}

impl Group<'_> {
    /// Aggregate the usable record of each part. An incomplete group never passes.
    pub(super) fn join(
        self,
        mut records: Vec<Value>,
        spare_refusals: Vec<Value>,
        refused: &Refused,
    ) -> Value {
        let manifest = &self.scopes.plan.manifest;
        let covered = &self.scopes.covered;
        let target_count = manifest.parts.len() - covered.len();
        let mut usable = records.len();
        let mut started = 0;
        if !self.dry {
            usable = 0;
            records = self
                .saved
                .attempts
                .iter()
                .enumerate()
                .filter_map(|(index, attempts)| {
                    let targeted = !covered.contains(&index);
                    if let Some(record) = reused_at(&self.reused, index) {
                        usable += 1;
                        started += 1;
                        return Some(record.clone());
                    }
                    let (verdict, active, latest) = inspect_read(self.state, attempts);
                    let record = match verdict {
                        Some((SeatVerdict::Pass, _)) if active.is_some() => {
                            latest.filter(|record| !crate::runs::terminal(record))
                        }
                        Some((_, record)) => {
                            usable += usize::from(targeted);
                            Some(record)
                        }
                        None => latest,
                    };
                    started += usize::from(targeted && record.is_some());
                    record
                })
                .collect();
        }
        let mut envelope = aggregate_group_seats(self.state, self.id, &records, self.dry);
        envelope["manifest"] = json!(manifest);
        envelope["manifest_digest"] = json!(self.manifest_digest);
        envelope["part_attempts"] = json!(self.saved.attempts);
        if !spare_refusals.is_empty() {
            envelope["spare_refusals"] = Value::Array(spare_refusals);
        }
        if !refused.answers().is_empty() {
            envelope["refused_legs"] = json!(refused.answers());
        }
        envelope["reused"] = self
            .reused
            .iter()
            .map(|proof| json!({"run_id":proof["run_id"],"index":proof["index"]}))
            .collect();
        // Only a consumer that joins every independently served family may accept this head.
        if !self.dry {
            envelope["passed"] = json!(false);
            if let Some(stopped) = &self.stopped {
                envelope["stopped"] = json!(stopped);
            }
            if usable != target_count || envelope["verdict"] == "PASS" || self.stopped.is_some() {
                if envelope["verdict"] != "REQUEST_CHANGES" && envelope["verdict"] != "NOREVIEW" {
                    envelope["verdict"] = json!("FAIL");
                }
                if usable != target_count {
                    envelope["incomplete"] = json!(true);
                    envelope["unstarted_groups"] = json!(target_count - started);
                    if started < target_count {
                        envelope["status"] = json!("failed");
                    }
                }
                let failure = self
                    .saved
                    .attempts
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(index, _)| !covered.contains(index))
                    .filter_map(|(_, attempts)| attempts.last())
                    .find_map(|attempt| attempt.failure.as_deref());
                let ended = self.ended.as_deref().filter(|_| usable != target_count);
                let ended = self.stopped.as_deref().or(ended);
                let reason = ended.or(failure).unwrap_or(if self.waiting_for_slots {
                    "review_parts_waiting_for_slots"
                } else if usable == target_count {
                    "review_parts_need_family_join"
                } else {
                    "review_parts_incomplete"
                });
                envelope["reason"] = json!(reason);
            }
        }
        envelope
    }
}
