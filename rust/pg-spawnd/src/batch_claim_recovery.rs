//! Recover a run that stopped at the repair limit without its replan: read its saved decision,
//! save the stop and queue the handoff before the claim is released.
use pg_worker_core::run::chain_record::{Admission, Receipt};
use serde_json::Value;
use std::path::Path;

/// Read a decision that reached its last durable batch step before the supervisor disappeared.
pub(super) fn saved_decision(
    path: &Path,
    journal: Value,
    admission: &Receipt<Admission>,
) -> Option<pg_spawnd::step_runner::Outcome> {
    use pg_spawnd::step_runner::{Inputs, Runner};
    let request =
        pg_spawnd::record_file::read_json(&path.with_file_name("native-request.json")).ok()?;
    let inputs = Inputs {
        repo: admission.common.repository.clone(),
        batch_key: request["card"]["batch_steps"]["batch_key"].as_str()?.into(),
        items: admission
            .common
            .items
            .iter()
            .map(|item| item.key.clone())
            .collect(),
        base: admission.detail.base_commit.clone(),
        brief: path.with_file_name("batch-brief.md").to_str()?.into(),
    };
    let steps = serde_json::from_value(journal).ok()?;
    // The run replays under the limit its start record carries.
    let limits = pg_spawnd::batch_steps_cli::review_limits(
        pg_worker_core::fix_rounds::review_limit(request["record"]["round_limit"].as_u64()),
    )
    .ok()?;
    Runner::resume(inputs, limits, steps).ok()?.terminal()
}

/// The batch and first item of the claim, for a run with no ledger of its own.
fn claim_ids(admission: &Receipt<Admission>) -> Option<(&str, &str)> {
    let item = admission.common.items.first()?;
    Some((admission.common.batch_id.as_str(), item.key.as_str()))
}

/// What the claim does after a settle: an error holds it, and an incident text is filed on the
/// items as the claim is released.
fn claim_outcome(settled: crate::native_writer::rounds::Settled) -> Result<Option<String>, String> {
    use crate::native_writer::rounds::Settled;
    match settled {
        Settled::Done => Ok(None),
        Settled::Retry => Err("replan not filed yet; claim kept".into()),
        Settled::Impossible(incident) => Ok(incident),
    }
}

/// A claim released without a replan files its incident on every item, which keeps the feeder
/// from picking the item again until it is planned anew. A refusal is an alarm, never silence;
/// the record says the incident is filed.
pub(super) fn file_incident(
    state: &Path,
    path: &Path,
    run: &str,
    admission: &Receipt<Admission>,
    incident: &str,
    file: impl Fn(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    for item in admission.common.items.iter().map(|item| &item.key) {
        if let Err(error) = file(item, incident) {
            eprintln!("batch claim alarm for {run}: {error}: {incident}");
        }
    }
    crate::native_writer::rounds::note_incident(state, path)
}

/// Settle the replan a run owes before its claim is released. The condition is the saved record
/// of the run (a stop or a replan record in `record.json`), not the step list, so direct runs and
/// runs whose review step failed are covered; a journal of an older worker that ended at the fourth
/// REQUEST_CHANGES without either is read last and gets the stop saved. A repeat changes nothing,
/// and a refusal keeps the claim for the next pass.
pub(super) fn queue_exhausted_replan(
    state: &Path,
    path: &Path,
    owner: Option<&Value>,
    admission: &Receipt<Admission>,
) -> Result<Option<String>, String> {
    use crate::native_writer::rounds::{settle_round_stop, Checkpoint, Proof};
    use pg_spawnd::step_runner::Outcome;
    let Some(record) = owner.filter(|record| crate::native_writer::rounds::limited(record)) else {
        return Ok(None);
    };
    if record["round_stop"].is_string() || record["replan_state"].is_object() {
        return claim_outcome(settle_round_stop(state, path, None, claim_ids(admission))?);
    }
    // Only a bound, settled step list of a run held to the limit can finish the run; a list the
    // command replay would refuse changes nothing.
    let verified = match pg_spawnd::batch_steps_cli::verified_journal(path.parent().unwrap_or(path))
    {
        Ok(verified) => verified,
        // The replay command settles a step that was in flight; the claim stays until it has.
        Err(reason) if reason.contains("in flight") => return Err(reason),
        Err(_) => return Ok(None),
    };
    if !matches!(
        saved_decision(path, verified, admission),
        Some(Outcome::FixRoundsExhausted { .. })
    ) {
        return Ok(None);
    }
    let proof = Proof::Checkpoint(Checkpoint::exhausted());
    if crate::native_writer::rounds::final_stop(record, &proof).is_err() {
        return Ok(None);
    }
    if record["status"] == "running" {
        // The return worker settles only a finished run: save the stop a live supervisor would
        // have, on the record as it is now.
        let reason = "round_cap: writer fix rounds exhausted";
        pg_worker_core::run::lifecycle::try_update(state, path, |current| {
            if current["status"] != "running" {
                return Ok(None);
            }
            let mut stopped = current.clone();
            stopped["status"] = serde_json::json!("failed");
            stopped["exit_code"] = serde_json::json!(5);
            stopped["reason"] = serde_json::json!(reason);
            stopped["error"] = serde_json::json!(reason);
            stopped["ended"] = serde_json::json!(pg_worker_core::run::finalize::now());
            Ok(Some(stopped))
        })
        .map_err(|error| error.to_string())?;
    }
    claim_outcome(settle_round_stop(
        state,
        path,
        Some("round_cap"),
        claim_ids(admission),
    )?)
}

/// Settle the replan of the repair limit for a run whose stop the proof decided.
#[cfg(test)]
pub(super) fn queue_round_cap(
    state: &Path,
    path: &Path,
    owner: Option<&Value>,
    admission: &Receipt<Admission>,
    proof: &crate::native_writer::rounds::Proof,
) -> Result<Option<String>, String> {
    let Some(reason) =
        owner.and_then(|record| crate::native_writer::rounds::final_stop(record, proof).ok())
    else {
        return Ok(None);
    };
    claim_outcome(crate::native_writer::rounds::settle_round_stop(
        state,
        path,
        Some(&reason),
        claim_ids(admission),
    )?)
}
