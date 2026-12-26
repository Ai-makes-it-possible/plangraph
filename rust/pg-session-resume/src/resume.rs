//! Claim the earliest eligible findings round and reconcile its durable receipt.

mod attempt;
use attempt::{previous_attempts, Attempt};
pub(crate) mod policy;
mod receipt;

use crate::engine::Config;
use crate::host::{log_launch_once, Host};
use crate::launch::{valid_claim, Claim};
use crate::persist::{launch_order, pending_path, repair_lane_copies};
use crate::record::{load_all_checked, write_durable, Agent, Record};
use crate::transcript::Transcript;
pub(crate) use receipt::saved_receipt;
pub use receipt::{settled_receipt, ReceiptKind, SettledReceipt};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

pub const DEFAULT_MIN_AVAILABLE_MIB: u64 = policy::DEFAULT_MIN_MIB;
const RETRY_DELAY_S: u64 = 60;
const MAX_ATTEMPTS: u64 = 3;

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

/// Publish each attempt event and distinct cause once, including after restarting the tick.
fn event(host: &mut dyn Host, rec: &Record, claim: &Claim, kind: &str, reason: &str) {
    let name = rec.label();
    let launch = rec.u64("ts").unwrap_or(0).to_string();
    let id = [
        ("name", name.as_str()),
        ("launch_ts", launch.as_str()),
        ("claim", claim.id.as_str()),
        ("reason", reason),
    ];
    let fields = if reason.is_empty() { &id[..3] } else { &id[..] };
    if !host.log_has(kind, fields) {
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

/// Deduplicate diagnostics per launch, transition, round and cause without writing the record.
fn notice(
    host: &mut dyn Host,
    rec: &Record,
    lane: &str,
    round: u64,
    kind: &str,
    why: &str,
    detail: &str,
) -> u32 {
    let round = round.to_string();
    u32::from(!log_launch_once(
        host,
        rec,
        &format!("resume-{kind}"),
        &[("lane", lane), ("round", &round), ("reason", why)],
        detail,
    ))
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

/// Reserve capacity for asynchronous starts whose memory use may not be visible yet.
struct Memory {
    floor: u64,
    reserved: u64,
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
    memory: &mut Memory,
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
    let available = host
        .mem_available_mb()
        .map(|mib| mib.saturating_sub(memory.reserved));
    if available.is_none_or(|mib| mib < memory.floor) {
        let available = available.map_or_else(|| "unknown".to_owned(), |mib| mib.to_string());
        return notice(
            host,
            rec,
            lane,
            round,
            "deferred",
            "ram-insufficient",
            &format!(" available_mib={available} required_mib={}", memory.floor),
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
        claimed_at: Some(host.now()),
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
    memory.reserved = memory.reserved.saturating_add(memory.floor);
    0
}

/// Reconcile every claim in the lane before considering a new one for its latest stop.
fn lane(
    host: &mut dyn Host,
    cfg: &Config,
    state: &Path,
    lane: &str,
    rows: &mut [Record],
    memory: &mut Memory,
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
    if failed > 0 {
        return failed;
    }
    let after = rows.iter().map(Record::resume_round).max().unwrap_or(0);
    let attempts: Vec<_> = rows
        .iter()
        .map(|row| Attempt::read(row).ok().flatten())
        .collect();
    let in_flight = |attempt: &Attempt| attempt.failed_at.is_none();
    let blocker = rows.iter().zip(&attempts).find_map(|(row, attempt)| {
        let reason = if pending_path(row).exists() {
            "lane-pending-stop"
        } else if !row.stopped() {
            "lane-live"
        } else if attempt.as_ref().is_some_and(in_flight) {
            "lane-unresolved-claim"
        } else {
            return None;
        };
        Some((row, reason))
    });
    if let Some((row, reason)) = blocker {
        let waiting = |round| {
            !rows.iter().zip(&attempts).any(|(row, attempt)| {
                row.stopped()
                    && attempt
                        .as_ref()
                        .is_some_and(|attempt| in_flight(attempt) && attempt.claim.round == round)
            })
        };
        return match policy::first_reserved_round(cfg, lane, after, waiting) {
            Some(round) => notice(host, row, lane, round, "deferred", reason, ""),
            None => 0,
        };
    }
    let previous = previous_attempts(rows, attempts.iter().flatten(), lane);
    let Some((index, rec)) = rows
        .iter()
        .enumerate()
        .max_by_key(|(_, rec)| launch_order(rec))
    else {
        return 0;
    };
    let pending = match policy::pending(cfg, rec, lane, after, |round| {
        previous
            .get(&round)
            .is_some_and(|(number, _)| *number >= MAX_ATTEMPTS)
    }) {
        Ok(Some(pending)) => pending,
        Ok(None) => return 0,
        Err((round, why)) => return notice(host, rec, lane, round, "refused", why, ""),
    };
    let rec = &mut rows[index];
    let number = if let Some(&(number, failed_at)) = previous.get(&pending.0) {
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
        memory,
    )
}

/// Reconcile existing local claims and start at most one eligible writer per lane.
pub fn resume_findings(host: &mut dyn Host, cfg: &Config, state: &Path, min_mib: u64) -> u32 {
    let incident = state.join("launch-records-unreadable");
    let Ok(records) = load_all_checked(&cfg.launch_dir) else {
        if !incident.is_file()
            && host.log("event=resume-refused reason=launch-records-unreadable")
            && write_durable(&incident, b"").is_err()
        {
            host.log("event=resume-diagnostic-failed reason=launch-record-incident-write");
        }
        return 1;
    };
    let cleared =
        std::fs::remove_file(&incident).and_then(|()| std::fs::File::open(state)?.sync_all());
    if cleared.is_err_and(|error| error.kind() != std::io::ErrorKind::NotFound) {
        host.log("event=resume-diagnostic-failed reason=launch-record-incident-clear");
    }
    let mut lanes = BTreeMap::<String, Vec<Record>>::new();
    for rec in records {
        if let Some(lane) = rec.lane() {
            lanes.entry(lane).or_default().push(rec);
        }
    }
    let failures = repair_lane_copies(host, cfg);
    let mut memory = Memory {
        floor: min_mib,
        reserved: 0,
    };
    failures
        + lanes
            .into_iter()
            .map(|(name, mut rows)| lane(host, cfg, state, &name, &mut rows, &mut memory))
            .sum::<u32>()
}
