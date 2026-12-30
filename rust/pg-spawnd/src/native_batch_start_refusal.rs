//! Settle an unreserved batch refusal against its locally owned admission.
use super::{commands, text};
use pg_spawnd::batch_steps_cli::Args;
use pg_worker_core::{
    admission::writer_capacity_reason,
    run::chain_record::{self, Admission, Step},
};
use serde_json::Value;
use std::{
    path::Path,
    time::{Duration, Instant},
};

/// Replay a durable refusal without reentering reservation or touching its claims.
pub(super) fn saved_capacity_refusal(record: &Value) -> Option<&str> {
    let reason = record["reason"].as_str()?;
    (record["status"] == "refused"
        && record["ended"].is_number()
        && record["error"] == reason
        && commands::unreserved(record)
        && writer_capacity_reason(reason).is_some())
    .then_some(reason)
}

/// End the bound, unreserved startup before returning the launcher's original grants.
pub(super) fn settle_capacity_refusal(
    state: &Path,
    path: &Path,
    record: &Value,
    card: &Value,
    args: &Args,
    reason: &str,
) -> Result<(), String> {
    let id = text(record, "run_id")?;
    if record["role"] != "implement"
        || record["status"] != "running"
        || !record["ended"].is_null()
        || !commands::unreserved(record)
        || !chain_record::owned(state, id, false)
            .get(Admission::FILE)
            .is_some_and(|receipt| receipt["state"] == "admitted")
    {
        return Err("no active local batch admission without a reservation".into());
    }
    let refusal = commands::start_refusal(
        record.clone(),
        path,
        crate::native_writer_cpu::BATCH_EXIT_CODE,
        reason.into(),
    )?;
    commands::publish_bound_refusal(state, path, record, &refusal)?;
    // Drive admission is a new operation after handoff, including after a deferred takeover.
    let deadline = Instant::now() + Duration::from_secs(45);
    if let Err(error) = crate::native_writer_host::abort_batch_launch(
        state,
        id,
        card,
        &args.items,
        reason,
        deadline,
    ) {
        eprintln!("batch grant return for {id}: {error}");
    }
    Ok(())
}
