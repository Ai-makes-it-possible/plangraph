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

/// A journal of an older worker can end at the fourth REQUEST_CHANGES without its replan: that
/// worker stopped at a later round. Queue the replan before the claim is released; a repeat
/// changes nothing, and a refusal keeps the claim for the next pass.
pub(super) fn queue_exhausted_replan(
    state: &Path,
    path: &Path,
    owner: Option<&Value>,
    admission: &Receipt<Admission>,
) -> Result<(), String> {
    use crate::native_writer::rounds::{Checkpoint, Proof};
    use pg_spawnd::step_runner::Outcome;
    // Only a bound, settled step list of a run held to the limit can finish the run; a list the
    // command replay would refuse changes nothing.
    let Some(record) = owner.filter(|record| crate::native_writer::rounds::limited(record)) else {
        return Ok(());
    };
    let verified = match pg_spawnd::batch_steps_cli::verified_journal(path.parent().unwrap_or(path))
    {
        Ok(verified) => verified,
        // The replay command settles a step that was in flight; the claim stays until it has.
        Err(reason) if reason.contains("in flight") => return Err(reason),
        Err(_) => return Ok(()),
    };
    if !matches!(
        saved_decision(path, verified, admission),
        Some(Outcome::FixRoundsExhausted { .. })
    ) {
        return Ok(());
    }
    let proof = Proof::Checkpoint(Checkpoint::exhausted());
    if crate::native_writer::rounds::final_stop(record, &proof).is_err() {
        return Ok(());
    }
    if let Some(running) = owner.filter(|record| record["status"] == "running") {
        // The return worker settles only a finished run: save the stop a live supervisor would have.
        let mut stopped = running.clone();
        let reason = "round_cap: writer fix rounds exhausted";
        stopped["status"] = serde_json::json!("failed");
        stopped["exit_code"] = serde_json::json!(5);
        stopped["reason"] = serde_json::json!(reason);
        stopped["error"] = serde_json::json!(reason);
        stopped["round_stop"] = serde_json::json!("round_cap");
        stopped["ended"] = serde_json::json!(pg_worker_core::run::finalize::now());
        pg_worker_core::run::lifecycle::publish(state, path, &stopped)
            .map_err(|error| error.to_string())?;
    }
    queue_round_cap(state, owner, admission, &proof)
}

/// Queue the replan of the repair limit for the batch of `admission`.
pub(super) fn queue_round_cap(
    state: &Path,
    owner: Option<&Value>,
    admission: &Receipt<Admission>,
    proof: &crate::native_writer::rounds::Proof,
) -> Result<(), String> {
    let Some(stopped) =
        owner.filter(|record| crate::native_writer::rounds::final_stop(record, proof).is_ok())
    else {
        return Ok(());
    };
    if crate::native_writer::rounds::tracked(stopped) {
        // A handoff still pending keeps the claim: the next pass retries it.
        return match crate::native_writer::rounds::stop_claimed(state, stopped, proof)? {
            Some("pending") => Err("replan handoff pending; claim kept".into()),
            _ => Ok(()),
        };
    }
    let message = |error: crate::errors::ToolError| error.into_error_data().message.to_string();
    // The ledger the run's own record belongs to, as the return job finds its original by it.
    let batch = owner
        .and_then(crate::round_progress::ledger_identity)
        .unwrap_or(&admission.common.batch_id);
    let item = &admission
        .common
        .items
        .first()
        .ok_or("batch claim has no item")?
        .key;
    let findings =
        crate::round_replan_ports::last_round_findings(state, batch, None).map_err(message)?;
    let queued = match owner.and_then(|record| record["run_id"].as_str()) {
        Some(run) => crate::round_replan::enqueue_native_return(
            state,
            batch,
            item,
            "round_cap",
            &findings,
            run,
        ),
        None => crate::round_replan::enqueue_return(state, batch, item, "round_cap", &findings),
    };
    queued.map(|_| ()).map_err(message)
}
