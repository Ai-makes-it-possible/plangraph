//! Recover a pick's admission from the local spawner lifecycle journal.
use super::*;
use crate::feeder::{
    picks::{PickAdmission, Saved},
    receipts,
};
use pg_worker_core::run::{
    chain_record::{self, Admission, Pick, Receipt, Step},
    lifecycle::native_supervisor_started,
    record::{is_terminal_status, valid_run_id},
    review_signal::is_origin_copy,
};

impl<T: Transport> Adapters<'_, T> {
    /// Confirm a local reply against the local owner receipts.
    pub(in crate::feeder) fn local_pick_admission(
        &self,
        state: &Path,
        pick: &Saved,
        reply: &Value,
    ) -> Result<Option<PickAdmission>, String> {
        let Some(run) = reply["run_id"].as_str().filter(|id| valid_run_id(id)) else {
            return Err("pick run id invalid".into());
        };
        if is_origin_copy(reply) {
            return Ok(None);
        }
        let chain = chain_record::owned(state, run, false);
        if !chain.contains_key(Admission::FILE)
            && chain_record::read::<Admission>(state, run)
                .map_err(|_| "pick admission unreadable")?
                .is_some()
        {
            return Err("pick_admission_conflict".into());
        }
        let mut row = reply.clone();
        row["chain"] = Value::Object(chain);
        admission(&row, pick)
    }

    /// Scan the local journal before accepting a match, within the feeder deadline.
    pub(in crate::feeder) fn recover_pick(
        &self,
        state: &Path,
        pick: &Saved,
    ) -> Result<Option<PickAdmission>, String> {
        let cap = Instant::now() + Duration::from_secs(30);
        let end = source_deadline().map_or(cap, |hard| hard.min(cap));
        let mut scan = pick.owner_scan(&self.state)?;
        loop {
            let mut cmd = Command::new("pg-spawnd");
            cmd.envs(self.env)
                .env("PLANGRAPH_SPAWN_STATE", state)
                .args(["runs", "--changed-since"])
                .arg(scan.cursor.to_string());
            let page =
                output_before(&mut cmd, Some(end)).map_err(|_| "pick_admission_unavailable")?;
            let rows = page["rows"]
                .as_array()
                .ok_or("pick_admission_unavailable")?;
            for row in rows {
                if let Some(result) = admission(row, pick)? {
                    if scan.found.as_ref().is_some_and(|old| old != &result) {
                        return Err("pick_admission_conflict".into());
                    }
                    scan.found = Some(result);
                }
            }
            if Instant::now() >= end {
                return Err("pick_admission_unavailable".into());
            }
            if page["more"] == false {
                return Ok(scan.found);
            }
            scan.cursor = page["next_cursor"]
                .as_u64()
                .filter(|next| *next > scan.cursor)
                .ok_or("pick_admission_unavailable")?;
            pick.save_owner_scan(&self.state, &scan)?;
        }
    }
}

/// Bind both receipts and distinguish registration from a supervisor start.
fn admission(row: &Value, pick: &Saved) -> Result<Option<PickAdmission>, String> {
    let claim = &row["chain"][Admission::FILE];
    if claim["batch_id"] != pick.id() || is_origin_copy(row) {
        return Ok(None);
    }
    let run = row["run_id"].as_str().ok_or("pick_admission_conflict")?;
    let admission: Receipt<Admission> =
        serde_json::from_value(claim.clone()).map_err(|_| "pick_admission_conflict")?;
    if row["role"] != "implement"
        || claim.get("fetched_from").is_some()
        || !receipts::picked_admission(&pick.receipt, &pick.input.card, &admission, run)
    {
        return Err("pick_admission_conflict".into());
    }
    let supervisor_started = native_supervisor_started(row);
    if pick.receipt.detail.previous_unstarted_run.as_deref() == Some(run) {
        return if supervisor_started {
            Err("pick_admission_conflict".into())
        } else {
            Ok(None)
        };
    }
    let receipt = &row["chain"][Pick::FILE];
    if receipt.is_null() {
        return Ok(None);
    }
    let observed: Receipt<Pick> =
        serde_json::from_value(receipt.clone()).map_err(|_| "pick_admission_conflict")?;
    if observed != pick.record_for_run(run) || receipt.get("fetched_from").is_some() {
        return Err("pick_admission_conflict".into());
    }
    let unstarted = !supervisor_started
        && row["ended"].is_number()
        && row["status"].as_str().is_some_and(is_terminal_status);
    if !unstarted && (row["status"] == "refused" || !supervisor_started) {
        return Ok(None);
    }
    Ok(Some(PickAdmission {
        run: run.into(),
        computer: admission.detail.computer,
        started: !unstarted,
    }))
}
