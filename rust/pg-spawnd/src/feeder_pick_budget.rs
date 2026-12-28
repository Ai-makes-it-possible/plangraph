//! Keep the feeder budget journal alongside the placed run and its exact claims.
use pg_spawnd::lane_keeper::StartBudget;
use pg_worker_core::{
    feeder::budget,
    run::{
        chain_record::{self, Admission, SUPERVISOR_START_FAILED},
        record::run_dir,
        record_file::{read_json, ReadError},
    },
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

/// Register one dispatch for the acquired epochs before publishing their admission.
pub(crate) fn dispatch(
    state: &Path,
    run: &str,
    host: &str,
    claims: &BTreeMap<String, u64>,
    cutoff: Instant,
) -> Result<(), String> {
    let directory = run_dir(state, run).map_err(|error| error.to_string())?;
    let status = super::status_path(&directory);
    let status = status.to_str().ok_or("pick status path is not UTF-8")?;
    let refusals = budget::reserve(&StartBudget, &directory, host, claims, Some(cutoff))
        .map_err(|error| format!("start budget unavailable: {error}"))?;
    if let Some(refusal) = refusals.first() {
        let reason = refusal["reason"].as_str().unwrap_or("start budget held");
        return Err(reason.into());
    }
    // Only this launcher can publish admission, so a failed dispatch cannot have started a writer.
    budget::dispatch(
        &StartBudget,
        &directory,
        claims,
        status,
        Some(cutoff),
        &mut false,
    )
    .map_err(|error| error.to_string())?;
    budget::admitted(&directory, claims, &json!({"run_id":run}));
    Ok(())
}

/// Save a registration or handoff refusal for settlement after releasing the claim.
pub(crate) fn record_refusal(
    state: &Path,
    run: &str,
    claims: &BTreeMap<String, u64>,
    reason: &str,
) {
    let Ok(directory) = run_dir(state, run) else {
        return;
    };
    if let Err(error) = budget::record_abandon(&directory, claims, refusal_outcome(reason)) {
        eprintln!("feeder start budget: {error}");
    }
}

/// Preserve the registration error before returning an already published admission.
pub(crate) fn record_registration_refusal(state: &Path, run: &str, reason: &str) {
    if let Ok(Some(admission)) = chain_record::read::<Admission>(state, run) {
        record_refusal(state, run, &admission.detail.epochs, reason);
    }
}

/// Describe a refused start using the same outcome whether settled now or by maintenance.
fn refusal_outcome(reason: &str) -> (&'static str, String) {
    let cause = reason
        .strip_prefix(SUPERVISOR_START_FAILED)
        .and_then(|text| text.strip_prefix(": "))
        .unwrap_or(reason);
    if matches!(
        cause,
        "kill_switch"
            | "pick_expired"
            | "setting_live"
            | "no_setting"
            | "no_decision"
            | "setting_unreadable"
            | "setting_invalid"
            | pg_spawnd::lane_launch::ADMISSION_TIMEOUT
    ) {
        ("capacity", cause.into())
    } else {
        budget::classify(&json!({"status":"refused","reason":reason}))
    }
}

/// Retry the saved outcome within the time left after Keeper returned the claim.
pub(crate) fn settle_refusal(state: &Path, run: &str, cutoff: Instant) {
    if let Ok(directory) = run_dir(state, run) {
        budget::reconcile(&StartBudget, &directory, &[], None, Some(cutoff));
    }
}

/// Settle a returned grant whose admission never made it to disk.
pub(crate) fn unpublished(
    state: &Path,
    run: &str,
    claims: &BTreeMap<String, u64>,
    reason: &str,
    cutoff: Instant,
) {
    let Ok(directory) = run_dir(state, run) else {
        return;
    };
    let outcome = if budget::may_release_without_run(&directory) {
        refusal_outcome(reason)
    } else {
        ("capacity", budget::redacted(reason))
    };
    budget::abandon(&StartBudget, &directory, claims, outcome, Some(cutoff));
}

/// Retry settlement from the local owner record after the claim watcher has reconciled it.
pub(crate) fn reconcile(state: &Path, run: &str, path: &Path) -> Result<(), String> {
    let directory = path.parent().ok_or("missing budget directory")?;
    if !budget::has_attempt(directory) {
        return Ok(());
    }
    let cutoff = Some(Instant::now() + Duration::from_secs(15));
    let Some(admission) =
        chain_record::read::<Admission>(state, run).map_err(|error| error.to_string())?
    else {
        // Pending claim recovery has exclusive ownership until it removes the pending file.
        if !directory.join("pending-batch-claim.json").exists() {
            budget::reconcile(&StartBudget, directory, &[], None, cutoff);
        }
        return Ok(());
    };
    match read_json(path) {
        Ok(row) => budget::reconcile(&StartBudget, directory, &[row], None, cutoff),
        Err(ReadError::Missing) if admission.common.state == "released" => {
            budget::abandon(
                &StartBudget,
                directory,
                &admission.detail.epochs,
                refusal_outcome(
                    admission
                        .common
                        .reason
                        .as_deref()
                        .unwrap_or("writer registration did not finish"),
                ),
                cutoff,
            );
        }
        Err(ReadError::Missing) => (),
        Err(ReadError::Invalid) => {
            return Err("writer budget outcome has an unreadable owner record".into())
        }
    }
    Ok(())
}
