//! Claim the earliest eligible findings round and reconcile its durable receipt.

pub(crate) mod policy;
mod receipt;

use crate::engine::Config;
use crate::host::Host;
use crate::launch::{valid_claim, Claim};
use crate::persist::{pending_path, record_order, repair_lane_copies};
use crate::record::{load_all_checked, Agent, Record};
use crate::transcript::Transcript;
pub use receipt::{settled_receipt, ReceiptKind, SettledReceipt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub const DEFAULT_MIN_AVAILABLE_MIB: u64 = policy::DEFAULT_MIN_MIB;
const RETRY_DELAY_S: u64 = 60;
const MAX_ATTEMPTS: u64 = 3;

#[derive(Clone, Deserialize, Serialize)]
struct Attempt {
    #[serde(flatten)]
    claim: Claim,
    transcript: Option<Transcript>,
    number: u64,
    failed_at: Option<u64>,
    failure: Option<String>,
}

impl Attempt {
    /// Read a durable claim and retain malformed evidence as an explicit refusal.
    fn read(rec: &Record) -> Result<Option<Self>, &'static str> {
        let Some(value) = rec
            .resume()
            .and_then(|r| r.get("claim"))
            .filter(|v| !v.is_null())
        else {
            return Ok(None);
        };
        let attempt: Self =
            serde_json::from_value(value.clone()).map_err(|_| "claim-record-invalid")?;
        if !valid_claim(&attempt.claim.id)
            || attempt.number == 0
            || attempt.number > MAX_ATTEMPTS
            || attempt.failed_at.is_some() != attempt.failure.is_some()
            || rec.lane().as_deref() != Some(&attempt.claim.lane)
            || rec.resume_str("head") != Some(&attempt.claim.head)
            || rec.resume_str("handle") != rec.handle()
            || attempt.claim.round <= rec.resume_round()
        {
            return Err("claim-record-invalid");
        }
        Ok(Some(attempt))
    }

    /// Keep the old round's attempt ceiling when a different pair becomes eligible.
    fn archive_previous(&self, rec: &mut Record) {
        let Ok(Some(previous)) = Self::read(rec) else {
            return;
        };
        if previous.claim.round == self.claim.round || previous.failed_at.is_none() {
            return;
        }
        let mut history = rec.value["resume_failed_rounds"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        history.insert(previous.claim.round.to_string(), json!({
            "lane": previous.claim.lane, "number": previous.number, "failed_at": previous.failed_at
        }));
        rec.set("resume_failed_rounds", Value::Object(history));
    }
}

/// Find the largest known attempt number for this round, even after another round was admitted.
fn previous_attempt(
    rows: &[Record],
    attempts: &[Attempt],
    lane: &str,
    round: u64,
) -> Option<(u64, u64)> {
    let key = round.to_string();
    let archived = rows.iter().filter_map(|row| {
        let old = row.value["resume_failed_rounds"].get(&key)?;
        if old["lane"] != lane {
            return None;
        }
        old["number"].as_u64().zip(old["failed_at"].as_u64())
    });
    attempts
        .iter()
        .filter(|a| a.claim.round == round)
        .filter_map(|a| Some((a.number, a.failed_at?)))
        .chain(archived)
        .max()
}

/// Record the durable state or report its write failure.
fn durable(host: &mut dyn Host, rec: &Record) -> bool {
    match rec.save() {
        Ok(()) => true,
        Err(error) => {
            host.log(&format!(
                "event=record-save-failed name={} error={error}",
                rec.label()
            ));
            false
        }
    }
}

/// Publish each attempt event once, including after restarting the tick.
fn event(host: &mut dyn Host, rec: &Record, claim: &Claim, kind: &str, reason: &str) {
    let name = rec.label();
    let launch = rec.u64("ts").unwrap_or(0).to_string();
    let id = [
        ("name", name.as_str()),
        ("launch_ts", launch.as_str()),
        ("claim", claim.id.as_str()),
    ];
    if !host.log_has(kind, &id) {
        let why = if reason.is_empty() {
            String::new()
        } else {
            format!(" reason={reason}")
        };
        host.log(&format!(
            "event={kind} name={name} launch_ts={launch} claim={} lane={} round={}{why}",
            claim.id, claim.lane, claim.round
        ));
    }
}

/// Deduplicate an admission refusal or a memory deferral until the lane or reason changes.
fn notice(
    host: &mut dyn Host,
    rec: &mut Record,
    lane: &str,
    round: u64,
    kind: &str,
    why: &str,
    detail: &str,
) -> u32 {
    let key = format!("{lane}/{round}/{kind}/{why}");
    if rec.str("resume_notice") == Some(&key) {
        return 0;
    }
    let name = rec.label();
    if host.log(&format!(
        "event=resume-{kind} name={name} lane={lane} round={round} reason={why}{detail}"
    )) {
        rec.set("resume_notice", json!(key));
        return u32::from(!durable(host, rec));
    }
    1
}

/// Persist a definite no-exec failure before the retry clock starts.
fn mark_failed(host: &mut dyn Host, rec: &mut Record, mut attempt: Attempt, why: &str) -> u32 {
    attempt.failed_at = Some(host.now());
    attempt.failure = Some(why.to_owned());
    rec.set_resume("claim", json!(attempt));
    if !durable(host, rec) {
        return 1;
    }
    event(host, rec, &attempt.claim, "resume-launch-failed", why);
    0
}

/// A fresh local kernel-generated identifier for a durable attempt.
fn claim_id() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/uuid")
        .ok()?
        .trim()
        .to_owned();
    valid_claim(&id).then_some(id)
}

struct Offer<'a> {
    lane: &'a str,
    round: u64,
    head: String,
    number: u64,
}

/// Reserve the next attempt after checking stable checkout, transcript and available RAM.
fn admit(
    host: &mut dyn Host,
    cfg: &Config,
    state: &Path,
    rec: &mut Record,
    Offer {
        lane,
        round,
        head,
        number,
    }: Offer<'_>,
    min_mib: u64,
) -> u32 {
    let refused = |host: &mut dyn Host, rec: &mut Record, why| {
        notice(host, rec, lane, round, "refused", why, "")
    };
    if rec.resume_str("handle") != rec.handle() || rec.handle().is_none() {
        return refused(host, rec, "no-resume-handle");
    }
    let cwd = match policy::worktree(host, rec, &head) {
        Ok(cwd) => cwd,
        Err(why) => return refused(host, rec, why),
    };
    let (transcript, offset) = if rec.agent() == Agent::OpenCode {
        (None, 0)
    } else {
        match host
            .transcript_file(rec)
            .and_then(|file| Transcript::capture(&file).ok())
        {
            Some((file, offset)) => (Some(file), offset),
            None => return refused(host, rec, "transcript-unavailable"),
        }
    };
    let Some(id) = claim_id() else {
        return refused(host, rec, "claim-id-unavailable");
    };
    let available = host.mem_available_mb();
    if available.is_none_or(|mib| mib < min_mib) {
        let available = available.map_or_else(|| "unknown".to_owned(), |mib| mib.to_string());
        return notice(
            host,
            rec,
            lane,
            round,
            "deferred",
            "ram-insufficient",
            &format!(" available_mib={available} required_mib={min_mib}"),
        );
    }
    let attempt = Attempt {
        claim: Claim {
            id,
            lane: lane.to_owned(),
            round,
            head,
            cwd,
            offset,
        },
        transcript,
        number,
        failed_at: None,
        failure: None,
    };
    attempt.archive_previous(rec);
    rec.set_resume("claim", json!(attempt));
    rec.remove("resume_notice");
    if !durable(host, rec) {
        return 1;
    }
    event(host, rec, &attempt.claim, "resume", "");
    if host
        .spawn_claim(state, &cfg.pr_dir, &attempt.claim)
        .is_err()
    {
        return mark_failed(host, rec, attempt, "wrapper-spawn-failed");
    }
    0
}

/// Reconcile every claim in the lane before considering a new one for its latest stop.
fn lane(
    host: &mut dyn Host,
    cfg: &Config,
    state: &Path,
    lane: &str,
    rows: &mut [Record],
    min_mib: u64,
) -> u32 {
    let mut failed = 0;
    for row in rows.iter_mut() {
        if let Some(proof) = receipt::saved_receipt(row, row.resume_round()) {
            event(host, row, &proof.claim, "resume-acked", "");
        }
        if row.stopped() && !pending_path(row).exists() {
            match Attempt::read(row) {
                Ok(Some(attempt)) => failed += receipt::settle(host, cfg, state, row, &attempt),
                Ok(None) => {}
                Err(why) => {
                    return failed
                        + notice(host, row, lane, row.resume_round(), "refused", why, "");
                }
            }
        }
    }
    if failed > 0
        || rows
            .iter()
            .any(|row| !row.stopped() || pending_path(row).exists())
    {
        return failed;
    }
    let attempts: Vec<_> = rows
        .iter()
        .filter_map(|row| Attempt::read(row).ok().flatten())
        .collect();
    if attempts.iter().any(|a| a.failed_at.is_none()) {
        return 0;
    }
    let after = rows.iter().map(Record::resume_round).max().unwrap_or(0);
    let Some((index, rec)) = rows
        .iter()
        .enumerate()
        .max_by_key(|(_, rec)| record_order(rec))
    else {
        return 0;
    };
    let pending = match policy::pending(cfg, rec, lane, after) {
        Ok(Some(pending)) => pending,
        Ok(None) => return 0,
        Err((round, why)) => {
            return notice(host, &mut rows[index], lane, round, "refused", why, "")
        }
    };
    let previous = previous_attempt(rows, &attempts, lane, pending.0);
    let rec = &mut rows[index];
    let number = if let Some((number, failed_at)) = previous {
        if number >= MAX_ATTEMPTS {
            return notice(
                host,
                rec,
                lane,
                pending.0,
                "refused",
                "resume-attempts-exhausted",
                "",
            );
        }
        if host
            .now()
            .checked_sub(failed_at)
            .is_none_or(|age| age < RETRY_DELAY_S)
        {
            return 0;
        }
        number + 1
    } else {
        1
    };
    let (round, head) = pending;
    admit(
        host,
        cfg,
        state,
        rec,
        Offer {
            lane,
            round,
            head,
            number,
        },
        min_mib,
    )
}

/// Reconcile existing local claims and start at most one eligible writer per lane.
pub fn resume_findings(host: &mut dyn Host, cfg: &Config, state: &Path, min_mib: u64) -> u32 {
    let Ok(records) = load_all_checked(&cfg.launch_dir) else {
        host.log("event=resume-refused reason=launch-records-unreadable");
        return 1;
    };
    let mut lanes = BTreeMap::<String, Vec<Record>>::new();
    for rec in records {
        if let Some(lane) = rec.lane() {
            lanes.entry(lane).or_default().push(rec);
        }
    }
    let failures = repair_lane_copies(host, cfg);
    failures
        + lanes
            .into_iter()
            .map(|(name, mut rows)| lane(host, cfg, state, &name, &mut rows, min_mib))
            .sum::<u32>()
}
