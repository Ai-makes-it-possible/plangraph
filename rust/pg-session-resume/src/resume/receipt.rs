//! Acknowledge an attempt only from its own wrapper and authoritative harness receipt.

use super::{durable, event, Attempt};
use crate::contract::read_findings_pair;
use crate::engine::Config;
use crate::host::Host;
use crate::launch::{claim_lock, read_claim_sidecar, Claim, ClaimProcess, ClaimSidecar, Identity};
use crate::persist::write_lane_resume;
use crate::record::{Agent, Record};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

const RECEIPT_GRACE_S: u64 = 60;

/// The proof that advanced this durable launch's round.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SettledReceipt {
    pub claim: Claim,
    pub child: Identity,
    pub launched_ns: u64,
    pub acknowledged_at: u64,
    pub session_name: String,
    pub handle: String,
    pub launch_ts: Option<u64>,
    pub launch_run: Option<String>,
    pub kind: ReceiptKind,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ReceiptKind {
    Transcript,
    Exec,
}

/// Read a receipt from the trusted launch record and verify its immutable pair and wrapper.
pub fn settled_receipt(
    state: &Path,
    pr_dir: &Path,
    rec: &Record,
    lane: &str,
    round: u64,
) -> Result<SettledReceipt, &'static str> {
    let receipt = saved_receipt(rec, round).ok_or("no-settled-receipt")?;
    if receipt.claim.lane != lane || receipt.claim.round != round || round > rec.resume_round() {
        return Err("receipt-launch-mismatch");
    }
    let sidecar = read_claim_sidecar(state, &receipt.claim.id)?.ok_or("no-claim-sidecar")?;
    if !sidecar.matches(&receipt.claim)
        || sidecar.child != Some(receipt.child)
        || sidecar.launched_ns != Some(receipt.launched_ns)
        || !sidecar.spawned
    {
        return Err("receipt-claim-mismatch");
    }
    verify_prompt(pr_dir, &receipt.claim, &sidecar)?;
    Ok(receipt)
}

/// Find the canonical receipt for this exact launch and round.
pub(crate) fn saved_receipt(rec: &Record, round: u64) -> Option<SettledReceipt> {
    let receipt = rec.value.get("resume_receipts")?.get(round.to_string())?;
    let receipt: SettledReceipt = serde_json::from_value(receipt.clone()).ok()?;
    (receipt.child.valid()
        && receipt.launched_ns > 0
        && receipt.launch_ts == rec.u64("ts")
        && receipt.launch_run.as_deref() == rec.str("run_id")
        && Some(receipt.handle.as_str()) == rec.handle()
        && receipt.session_name == rec.label()
        && receipt.claim.round == round
        && rec.lane().as_deref() == Some(&receipt.claim.lane))
    .then_some(receipt)
}

/// Confirm that the retained argv is the exact immutable findings payload.
fn verify_prompt<'a>(
    pr_dir: &Path,
    claim: &Claim,
    sidecar: &'a ClaimSidecar,
) -> Result<&'a str, &'static str> {
    let prompt = sidecar.prompt.as_deref().ok_or("no-exec-prompt")?;
    let verified = read_findings_pair(pr_dir, &claim.lane, claim.round, &claim.head)?;
    if verified.as_deref() != Some(prompt) {
        return Err("claim-prompt-mismatch");
    }
    Ok(prompt)
}

/// Decide whether an identity can be adopted while live or trusted after a recorded exit.
fn usable_child(
    host: &dyn Host,
    claim: &Claim,
    sidecar: &ClaimSidecar,
    child: Identity,
    agent: Agent,
) -> bool {
    let owner = host.claim_process(sidecar.wrapper, claim);
    let writer = host.claim_process(child, claim);
    let verified = |process| matches!(process, ClaimProcess::Matches | ClaimProcess::Gone);
    if agent != Agent::OpenCode {
        // A replacement PID confirms that the original process exited. The transcript still
        // has to prove acceptance of this claim's exact prompt.
        let known = |process| verified(process) || process == ClaimProcess::Reused;
        return known(owner) && known(writer);
    }
    verified(owner) && verified(writer)
        || sidecar.exit.is_some()
            && (verified(owner) || owner == ClaimProcess::Reused)
            && matches!(writer, ClaimProcess::Gone | ClaimProcess::Reused)
}

/// A positive launch alone is only a receipt for the harness with no transcript.
fn accepted(
    rec: &Record,
    attempt: &Attempt,
    prompt: &str,
) -> Result<Option<ReceiptKind>, &'static str> {
    if rec.agent() == Agent::OpenCode {
        return Ok(Some(ReceiptKind::Exec));
    }
    let file = attempt
        .transcript
        .as_ref()
        .ok_or("transcript-not-captured")?;
    file.has_receipt(attempt.claim.offset, prompt)
        .map(|yes| yes.then_some(ReceiptKind::Transcript))
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidData => "transcript-replaced-or-truncated",
            std::io::ErrorKind::NotFound => "transcript-missing",
            _ => "transcript-read-io",
        })
}

/// Transition to running and publish the lane projection after the record is durable.
fn acknowledge(
    host: &mut dyn Host,
    cfg: &Config,
    rec: &mut Record,
    receipt: SettledReceipt,
) -> u32 {
    let round = receipt.claim.round;
    let lane = receipt.claim.lane.clone();
    let mut receipts = rec
        .value
        .get("resume_receipts")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    receipts.insert(round.to_string(), json!(receipt));
    rec.set("resume_receipts", Value::Object(receipts));
    let job = (rec.agent() == Agent::Claude)
        .then(|| host.resumed_job_id(rec))
        .flatten();
    if rec.agent() == Agent::Claude {
        rec.set("job_id", json!(job));
    }
    rec.set("pid", json!(receipt.child.pid));
    rec.set("pid_start", json!(receipt.child.start));
    rec.set("state", json!("running"));
    rec.set("lifecycle_seq", json!(rec.sequence().saturating_add(1)));
    rec.remove("stopped_ts");
    rec.remove("resume_notice");
    rec.set_resume("claim", Value::Null);
    rec.set_resume("round", json!(round));
    rec.set_resume("head", json!(receipt.claim.head));
    if !durable(host, rec) {
        return 1;
    }
    event(host, rec, &receipt.claim, "resume-acked", "");
    u32::from(!write_lane_resume(host, cfg, rec, &lane))
}

/// Reconcile claims that have not published a positive exec. Absence under the owner lock
/// proves no exec because the wrapper publishes ownership before dispatch.
fn recover_unpublished(
    host: &mut dyn Host,
    state: &Path,
    rec: &mut Record,
    attempt: &Attempt,
) -> u32 {
    let claim = &attempt.claim;
    let Some(since) = attempt.claimed_at else {
        // Old claims didn't carry an admission timestamp. Start their grace clock on disk.
        let mut observed = attempt.clone();
        observed.claimed_at = Some(host.now());
        rec.set_resume("claim", json!(observed));
        return u32::from(!durable(host, rec));
    };
    if host
        .now()
        .checked_sub(since)
        .is_none_or(|age| age < RECEIPT_GRACE_S)
    {
        return 0;
    }
    let _lock = match claim_lock(state, &claim.id) {
        Ok(lock) => lock,
        Err(why) => {
            event(host, rec, claim, "resume-receipt-pending", why);
            return 0;
        }
    };
    match read_claim_sidecar(state, &claim.id) {
        Ok(None) => super::mark_failed(host, rec, attempt.clone(), "wrapper-not-started"),
        Ok(Some(sidecar)) if sidecar.matches(claim) && !sidecar.spawned => {
            if let Some(why) = sidecar.failure.as_deref() {
                super::mark_failed(host, rec, attempt.clone(), why)
            } else if sidecar.exec_pending == Some(false) {
                super::mark_failed(host, rec, attempt.clone(), "wrapper-exited-before-exec")
            } else {
                event(
                    host,
                    rec,
                    claim,
                    "resume-receipt-pending",
                    "exec-outcome-unknown",
                );
                0
            }
        }
        Ok(Some(sidecar)) if sidecar.matches(claim) => 0, // Published after the initial read.
        _ => {
            event(host, rec, claim, "resume-claim-unreadable", "");
            0
        }
    }
}

/// Settle a known failure, exact receipt, or still-ambiguous claim without launching again.
pub(super) fn settle(
    host: &mut dyn Host,
    cfg: &Config,
    state: &Path,
    rec: &mut Record,
    attempt: &Attempt,
) -> u32 {
    let claim = &attempt.claim;
    event(host, rec, claim, "resume", "");
    if let Some(why) = &attempt.failure {
        event(host, rec, claim, "resume-launch-failed", why);
        return 0;
    }
    let sidecar = match read_claim_sidecar(state, &claim.id) {
        Ok(Some(sidecar)) if sidecar.matches(claim) => sidecar,
        Ok(None) => return recover_unpublished(host, state, rec, attempt),
        _ => {
            event(host, rec, claim, "resume-claim-unreadable", "");
            return 0;
        }
    };
    if let Some(why) = sidecar.failure.as_deref() {
        return super::mark_failed(host, rec, attempt.clone(), why);
    }
    let (Some(child), Some(launched_ns), Some(launched_at)) =
        (sidecar.child, sidecar.launched_ns, sidecar.launched_at)
    else {
        return recover_unpublished(host, state, rec, attempt);
    };
    let receipt = if usable_child(host, claim, &sidecar, child, rec.agent()) {
        verify_prompt(&cfg.pr_dir, claim, &sidecar)
            .and_then(|prompt| accepted(rec, attempt, prompt))
    } else {
        Err("claim-process-unverified")
    };
    if let Err(why) = receipt {
        event(host, rec, claim, "resume-receipt-unreadable", why);
    }
    if let (Ok(Some(kind)), Some(handle)) = (receipt, rec.handle()) {
        let proof = SettledReceipt {
            claim: claim.clone(),
            child,
            launched_ns,
            acknowledged_at: host.now(),
            session_name: rec.label(),
            handle: handle.to_owned(),
            launch_ts: rec.u64("ts"),
            launch_run: rec.str("run_id").map(str::to_owned),
            kind,
        };
        return acknowledge(host, cfg, rec, proof);
    }
    if host
        .now()
        .checked_sub(launched_at)
        .is_some_and(|age| age >= RECEIPT_GRACE_S)
    {
        event(host, rec, claim, "resume-receipt-pending", "");
    }
    0
}
