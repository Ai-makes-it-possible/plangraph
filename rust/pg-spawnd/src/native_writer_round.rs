//! Number native fix turns in the executing host's batch ledger.
use super::Driver;
use crate::{placement::Args, round_progress};
use serde_json::{json, Value};
use std::path::Path;

/// Admit the native run before its first turn and keep the ledger lock until it is saved.
pub(crate) fn admit(
    state: &Path,
    request: &Value,
    record: &mut Value,
) -> Result<round_progress::Admission, String> {
    let mut card = request["card"].clone();
    if card["item_key"].is_null() {
        if let Some(item) = card["item_keys"][0]
            .as_str()
            .or(record["item_key"].as_str())
        {
            card["item_key"] = json!(item);
        }
    }
    if card["batch_key"].is_null() && card["item_key"].is_string() {
        card["batch_key"] = card["item_key"].clone();
    }
    let args: Args = json!({"role":"implement","card":card,"prompt":request["prompt"]})
        .as_object()
        .unwrap()
        .clone();
    let admission = round_progress::admit(state, &args).map_err(|error| {
        round_progress::record_refusal(
            state,
            record["host"].as_str().unwrap_or("unknown"),
            &args,
            error,
        )
        .map(|refusal| {
            refusal["error"]
                .as_str()
                .unwrap_or("round admission refused")
                .to_owned()
        })
        .unwrap_or_else(|error| error.into_error_data().message.to_string())
    })?;
    if admission.fields["batch_key"].is_string() {
        record["round_pr"] = card["pr"].clone();
        record["role"] = json!("implement");
        record["item_key"] = admission.fields["round_item_key"].clone();
        record
            .as_object_mut()
            .unwrap()
            .extend(admission.fields.as_object().unwrap().clone());
    }
    Ok(admission)
}

/// A pre-ledger run can still finish with its original local progress record.
pub(crate) fn tracked(record: &Value) -> bool {
    record["batch_key"].is_string() && record["round_item_key"].is_string()
}

/// Whether the saved start record carries the repair limit this version writes. A run without
/// it follows the earlier rule in every command.
pub(crate) fn limited(record: &Value) -> bool {
    record["round_limit"].is_u64()
}

/// A run held to the repair limit and followed in the batch ledger.
pub(crate) fn capped(record: &Value) -> bool {
    limited(record) && tracked(record)
}

/// Repair limit of the run, from its start record.
pub(crate) fn repair_limit(record: &Value) -> u64 {
    pg_worker_core::fix_rounds::repair_limit(record["round_limit"].as_u64())
}

/// Reviews the run may hold, from its start record.
pub(crate) fn review_limit(record: &Value) -> u64 {
    pg_worker_core::fix_rounds::review_limit(record["round_limit"].as_u64())
}

/// Proof that the stop receipt of a resume matches the run: issued only by the receipt check.
pub(crate) struct Receipt(());

impl Receipt {
    pub(crate) fn verified() -> Self {
        Self(())
    }
}

/// Proof that the saved batch step list is the one its binding names, with no step in flight and
/// its last decision the exhausted review budget: issued only by the checkpoint check.
pub(crate) struct Checkpoint(());

impl Checkpoint {
    pub(crate) fn exhausted() -> Self {
        Self(())
    }
}

/// What a caller verified before asking whether the run is finally stopped.
pub(crate) enum Proof<'a> {
    /// The live ledger of the run itself decided the stop rule named.
    Live(&'a str),
    /// A resume command whose landing-stop receipt matches the run.
    Receipt(Receipt),
    /// The claim watch read an exhausted, bound step list of the run.
    Checkpoint(Checkpoint),
}

/// The one decision that a run is finally stopped. The claim watch, the resume commands and the
/// stall path call only this; nothing else queues a terminal replan, closes a pull request or
/// releases claims. Returns the stop reason, or why the run is not finally stopped.
pub(crate) fn final_stop(record: &Value, proof: &Proof) -> Result<String, &'static str> {
    if !limited(record) {
        // A run from before the limit follows the earlier rule: only its live ledger stops it.
        return match proof {
            Proof::Live(reason) => Ok((*reason).to_owned()),
            _ => Err("run started before the repair limit"),
        };
    }
    if record["status"] == "completed" {
        return Err("run completed and pushed");
    }
    match proof {
        Proof::Live(reason) => Ok((*reason).to_owned()),
        Proof::Checkpoint(_) => Ok("round_cap".to_owned()),
        Proof::Receipt(_) if !tracked(record) => Err("run has no batch ledger"),
        Proof::Receipt(_) => resume_stop(record)
            .map(str::to_owned)
            .ok_or("below the repair limit"),
    }
}

/// Last allocated batch round, including fixes made in this session.
fn last_number(record: &Value) -> u64 {
    record["native_fix_rounds"]
        .as_array()
        .and_then(|rounds| rounds.last())
        .and_then(|round| round["writer_round"].as_u64())
        .or_else(|| record["writer_round"].as_u64())
        .unwrap_or(0)
}

/// Check the batch ceiling before starting another turn.
pub(super) fn at_cap(record: &Value) -> bool {
    last_number(record) >= review_limit(record)
}

/// Reviews a run without a batch ledger has held, across its resumes.
pub(crate) fn review_rounds_used(record: &Value) -> u64 {
    if !limited(record) {
        return record["review_rounds"].as_u64().unwrap_or(0);
    }
    let counted = record["review_rounds_carried"]
        .as_u64()
        .unwrap_or(0)
        .saturating_add(record["review_rounds"].as_u64().unwrap_or(0));
    // A run saved before the counter held its reviews only in the list.
    let listed = record["reviews"].as_array().map_or(0, Vec::len) as u64;
    counted.max(listed)
}

/// A saved session cannot bypass its ledger stop, or its review budget, through an explicit resume.
pub(crate) fn resume_stop(record: &Value) -> Option<&str> {
    if !limited(record) {
        return tracked(record)
            .then(|| {
                record["round_stop"]
                    .as_str()
                    .or_else(|| at_cap(record).then_some("round_cap"))
            })
            .flatten();
    }
    // A head waiting for its push that the push retry accepts (the accepted head or its bounded
    // check-fix descendant) is published, never repaired: the limit does not apply.
    let accepted_push = record["push_pending"]
        .as_str()
        .is_some_and(|head| super::push::accepted_review(record, head));
    if accepted_push {
        return None;
    }
    if !tracked(record) {
        return (review_rounds_used(record) >= review_limit(record)).then_some("round_cap");
    }
    record["round_stop"]
        .as_str()
        .or_else(|| at_cap(record).then_some("round_cap"))
}

/// A saved run that meets its limit on a resume keeps the stop: the replan record
/// (`replan_state`) is settled by `settle_round_stop`. Nothing is changed unless `final_stop` says so.
pub(crate) fn stop_saved(
    state: &Path,
    record_path: &Path,
    record: &Value,
    proof: &Proof,
) -> Result<(), String> {
    let Ok(reason) = final_stop(record, proof) else {
        return Ok(());
    };
    settle_round_stop(state, record_path, Some(&reason), None).map(|_| ())
}

/// What a settle of the replan record left, for the caller that holds or releases a claim.
#[derive(Debug, PartialEq)]
pub(crate) enum Settled {
    /// The replan job exists, or there is nothing to settle: the claim may go over to it.
    Done,
    /// The replan is wanted or failing inside its limits: keep the claim.
    Retry,
    /// No replan can be filed: release the claim, filing the incident text when there is one.
    Impossible(Option<String>),
}

/// The one settle of a finally stopped run's replan. It reads `record.json` itself under the
/// record lock, never a state a caller holds, steps `replan_state::next`, and writes back the
/// replan fields (and the stop reason when none is saved) and nothing else: never the status, the
/// end time or the exit code. Called at the stop itself, by the claim watch before every release
/// and on the resume of an ended run. `ids` is the batch and first item of the claim, for a run
/// with no ledger of its own.
pub(crate) fn settle_round_stop(
    state: &Path,
    path: &Path,
    stop: Option<&str>,
    ids: Option<(&str, &str)>,
) -> Result<Settled, String> {
    use crate::replan_state::{Claim, Event};
    let now = pg_worker_core::run::finalize::now() as u64;
    let Some((mut step, record)) = step_record(state, path, stop, Event::Due, now)? else {
        return Ok(Settled::Done);
    };
    if step.enqueue {
        let reason = record["round_stop"].as_str().unwrap_or("round_cap");
        let event = match enqueue_for(state, &record, reason, ids) {
            Ok(true) => Event::Filed,
            Ok(false) => Event::Refused("no replan job exists after the enqueue".into()),
            Err(error) if error.starts_with("missing ") => Event::Impossible(error),
            Err(error) => Event::Refused(error),
        };
        match step_record(state, path, None, event, now)? {
            Some((after, _)) => step = after,
            None => return Ok(Settled::Done),
        }
    }
    Ok(match step.claim {
        Claim::Hold => Settled::Retry,
        Claim::Handover => Settled::Done,
        Claim::Release { incident } => Settled::Impossible(incident),
    })
}

/// Record that the incident of a released claim is filed, so a later pass does not file it again.
pub(crate) fn note_incident(state: &Path, path: &Path) -> Result<(), String> {
    let now = pg_worker_core::run::finalize::now() as u64;
    step_record(state, path, None, crate::replan_state::Event::Noted, now).map(|_| ())
}

/// Step the replan record of the run in `record.json` under the record lock; `None` when the
/// record holds no stop to settle.
fn step_record(
    state: &Path,
    path: &Path,
    stop: Option<&str>,
    event: crate::replan_state::Event,
    now: u64,
) -> Result<Option<(crate::replan_state::Step, Value)>, String> {
    use crate::replan_state::{next, read, write};
    let mut taken = None;
    pg_worker_core::run::lifecycle::try_update(state, path, |current| {
        let reason = current["round_stop"]
            .as_str()
            .or(stop)
            .or_else(|| current["replan_state"].is_object().then_some("round_cap"));
        let Some(reason) = reason.filter(|_| limited(current) && current["status"] != "completed")
        else {
            return Ok(None);
        };
        let step = next(read(current, now).as_ref(), event, now);
        let mut updated = current.clone();
        updated["round_stop"] = json!(reason);
        write(&mut updated, &step.state);
        taken = Some((step, updated.clone()));
        Ok(Some(updated))
    })
    .map_err(|error| error.to_string())?;
    Ok(taken)
}

/// Queue the replan job of a stopped run: the ledger's own job for a tracked run, and the return
/// job of the claim's batch and item for one without a ledger. One job per batch and item or
/// pull request: a repeat finds the job and creates no second one.
fn enqueue_for(
    state: &Path,
    record: &Value,
    reason: &str,
    ids: Option<(&str, &str)>,
) -> Result<bool, String> {
    if tracked(record) {
        return queue(state, record, reason);
    }
    let (claim_batch, item) = ids.ok_or("missing batch and item of the claim")?;
    let message = |error: crate::errors::ToolError| error.into_error_data().message.to_string();
    let batch = round_progress::ledger_identity(record).unwrap_or(claim_batch);
    let findings =
        crate::round_replan_ports::last_round_findings(state, batch, None).map_err(message)?;
    match record["run_id"].as_str() {
        Some(run) => {
            crate::round_replan::enqueue_native_return(state, batch, item, reason, &findings, run)
        }
        None => crate::round_replan::enqueue_return(state, batch, item, reason, &findings),
    }
    .map(|_| true)
    .map_err(message)
}

/// One step of the replan record for the live supervisor, which owns its record: the state is
/// saved before the enqueue and again after it, so a crash between any two steps replays to the
/// same end.
pub(crate) fn file_replan(
    record: &mut Value,
    save: &mut dyn FnMut(&Value) -> Result<(), String>,
    enqueue: &mut dyn FnMut(&Value) -> Result<bool, String>,
) -> Result<crate::replan_state::Step, String> {
    use crate::replan_state::{next, read, write, Event};
    let now = pg_worker_core::run::finalize::now() as u64;
    let mut step = next(read(record, now).as_ref(), Event::Due, now);
    write(record, &step.state);
    save(record)?;
    if step.enqueue {
        let event = match enqueue(record) {
            Ok(true) => Event::Filed,
            Ok(false) => Event::Refused("no replan job exists after the enqueue".into()),
            Err(error) if error.starts_with("missing ") => Event::Impossible(error),
            Err(error) => Event::Refused(error),
        };
        step = next(Some(&step.state), event, now);
        write(record, &step.state);
        save(record)?;
    }
    Ok(step)
}

/// Cause of a round that a refused push opened.
pub(crate) const PUSH_GATE: &str = "push_gate";

/// Record the failing observation before starting its fix and queue the shared replan on a stop.
pub(crate) fn observe(
    driver: &mut impl Driver,
    record: &mut Value,
    head: &str,
    cause: &str,
    blockers: u64,
    output: &str,
) -> Result<Option<&'static str>, String> {
    if !tracked(record) {
        return Ok(None);
    }
    let last = last_number(record);
    let duplicate = record["native_fix_rounds"]
        .as_array()
        .and_then(|rounds| rounds.last())
        .is_some_and(|round| round["head"] == head && round["round_cause"] == cause);
    if !duplicate && !at_cap(record) {
        let round = json!({"writer_round":last+1, "head":head, "round_cause":cause,
            "round_failing_checks":if cause == "review_finding" { 0 } else { blockers },
            "round_blockers":blockers,
            "round_high_files":(cause == "review_finding").then(|| round_progress::high_files(output)),
            "round_output":pg_worker_core::redact::redacted_tail(output, 200, 24_000)});
        record
            .as_object_mut()
            .unwrap()
            .entry("native_fix_rounds")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or("invalid native round ledger")?
            .push(round);
    }
    let counts = record["previous_confirmed_blockers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .chain(
            record["native_fix_rounds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| entry["round_blockers"].as_u64()),
        )
        .collect::<Vec<_>>();
    let churn = cause == "review_finding"
        && round_progress::high_file_churn(
            record["native_fix_rounds"]
                .as_array()
                .into_iter()
                .flatten()
                .map(review_high_files),
        );
    // The earlier rule counted the round about to start against a ceiling of its own.
    let (next, ceiling) = if limited(record) {
        (last_number(record), repair_limit(record))
    } else {
        (last_number(record).saturating_add(1), repair_limit(record))
    };
    let stop = churn
        .then_some(round_progress::HIGH_FILE_CHURN)
        .or_else(|| {
            round_progress::stop_reason_within(
                &counts,
                next,
                record["narrow_fix"] == true,
                record["round_progress_since"].as_u64().unwrap_or(0) as usize,
                ceiling,
            )
        });
    driver.save(record)?;
    if let Some(reason) = stop {
        // The stop is saved before the replan is tried; a replan that is not filed is stepped again
        // by the next resume or claim pass, and the review does not end as a success meanwhile.
        record["round_stop"] = json!(reason);
        let live = final_stop(record, &Proof::Live(reason)).is_ok();
        if let (true, Some(state)) = (live, driver.round_state().map(Path::to_path_buf)) {
            let step = file_replan(record, &mut |saved| driver.save(saved), &mut |saved| {
                queue(&state, saved, reason)
            })?;
            if step.state != crate::replan_state::Replan::Filed {
                return Err(format!(
                    "round_stop: {reason}: review ended, replan not filed yet"
                ));
            }
        } else {
            driver.save(record)?;
        }
    }
    Ok(stop)
}

/// Use the original HIGH paths when available, with a fallback for older ledgers.
pub(crate) fn review_high_files(round: &Value) -> Value {
    if round["round_cause"] != "review_finding" {
        return Value::Null;
    }
    if round["round_high_files"].is_array() {
        return round["round_high_files"].clone();
    }
    round_progress::high_files(round["round_output"].as_str().unwrap_or_default())
}

/// Use the existing PR stall and PR-less return jobs for a native round stop; a repeat changes
/// nothing. Returns whether a job of this content exists afterwards. Only `file_replan` callers use it.
fn queue(state: &Path, record: &Value, reason: &str) -> Result<bool, String> {
    let batch = record["batch_key"]
        .as_str()
        .ok_or("missing batch key for replan")?;
    let item = record["round_item_key"]
        .as_str()
        .ok_or("missing item key for replan")?;
    let result = match record["round_pr"].as_str() {
        Some(pr) if matches!(reason, "round_cap" | round_progress::HIGH_FILE_CHURN) => {
            crate::round_replan::enqueue(state, batch, item, pr, reason)
                .map(|_| crate::round_replan::terminal_exists(state, batch, pr))
        }
        Some(pr) => {
            let level = record["round_escalation"].as_u64().unwrap_or(0) + 1;
            crate::round_replan::stall_status(state, batch, pr, level).and_then(|saved| {
                if saved.is_none() {
                    crate::round_replan::enqueue_stall(state, batch, item, pr, level, reason)?;
                }
                Ok(crate::round_replan::stall_status(state, batch, pr, level)?.is_some())
            })
        }
        None => {
            let findings = crate::round_replan_ports::last_round_findings(state, batch, None)
                .map_err(|error| error.into_error_data().message.into_owned())?;
            if record["round_cause"] == "initial" {
                crate::round_replan::enqueue_native_return(
                    state,
                    batch,
                    item,
                    reason,
                    &findings,
                    record["run_id"]
                        .as_str()
                        .ok_or("missing native run ID for replan")?,
                )
            } else {
                crate::round_replan::enqueue_return(state, batch, item, reason, &findings)
            }
            .map(|_| true)
        }
    };
    result.map_err(|error| error.into_error_data().message.to_string())
}

/// Record reviewer blockers and apply the stop rule for this writer's ledger.
pub(super) fn review_stop(
    driver: &mut impl Driver,
    record: &mut Value,
    head: &str,
    text: &str,
) -> Result<Option<&'static str>, (i32, String)> {
    let blockers = super::high_med(text);
    let aligned = tracked(record);
    if record["round_counts"].as_array().is_none() {
        record["round_counts"] = json!([]);
    }
    let counts = record["round_counts"].as_array_mut().unwrap();
    counts.push(json!(blockers));
    if aligned {
        observe(driver, record, head, "review_finding", blockers, text)
            .map_err(|reason| (7, reason))
    } else {
        let counts = counts.iter().filter_map(Value::as_u64).collect::<Vec<_>>();
        Ok(super::round_stop(&counts, record["round_limit"].as_u64())
            .or_else(|| super::round_cap(record).then_some("round_cap")))
    }
}

/// Count the failed steps of the receipt for `head`, with one for a gate that failed before it.
pub(crate) fn failed_checks(cwd: &std::path::Path, head: &str) -> u64 {
    pg_worker_core::worktree::fast_check_stamp(cwd, head)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .filter(|receipt| receipt.lines().next() == Some(&format!("head {head}")))
        .map_or(1, |receipt| {
            receipt
                .lines()
                .filter(|line| line.starts_with("check "))
                .filter_map(|line| {
                    line.split_whitespace()
                        .nth(2)?
                        .strip_prefix("rc=")?
                        .parse::<i32>()
                        .ok()
                })
                .filter(|&rc| rc != 0)
                .count()
                .max(1) as u64
        })
}
