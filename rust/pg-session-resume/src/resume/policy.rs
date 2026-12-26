//! The conditions that permit a stopped launch to receive a new findings round.

use crate::contract::{findings_rounds, lane_head, read_findings_pair, valid_head};
use crate::engine::Config;
use crate::host::Host;
use crate::record::Record;
use std::path::{Path, PathBuf};

pub(super) const DEFAULT_MIN_MIB: u64 = 2048;

/// Attach a lane-wide deferral to the first unconsumed round without an active claim.
pub(super) fn first_reserved_round(
    cfg: &Config,
    lane: &str,
    after: u64,
    waiting: impl Fn(u64) -> bool,
) -> Option<u64> {
    findings_rounds(&cfg.pr_dir, lane)
        .ok()?
        .into_iter()
        .find(|round| *round > after && waiting(*round))
}

/// The earliest complete matching pair after the newest round already consumed in the lane.
pub(super) fn pending(
    cfg: &Config,
    rec: &Record,
    lane: &str,
    after: u64,
    exhausted: impl Fn(u64) -> bool,
) -> Result<Option<(u64, String)>, (u64, &'static str)> {
    let rounds = findings_rounds(&cfg.pr_dir, lane).map_err(|why| (after, why))?;
    let mut candidates = rounds.into_iter().filter(|n| *n > after).peekable();
    let Some(&first) = candidates.peek() else {
        return Ok(None);
    };
    let head = rec
        .resume_str("head")
        .filter(|head| valid_head(head))
        .ok_or((first, "no-stop-head"))?;
    match lane_head(&cfg.pr_dir, lane) {
        Ok(current) if current == head => {}
        Ok(_) => return Err((first, "head-superseded")),
        Err(_) => return Err((first, "no-lane-head")),
    }
    let mut refusal = None;
    for round in candidates {
        match read_findings_pair(&cfg.pr_dir, lane, round, head) {
            Ok(Some(_)) if !exhausted(round) => return Ok(Some((round, head.to_owned()))),
            Ok(Some(_)) => {
                refusal.get_or_insert((round, "resume-attempts-exhausted"));
            }
            Ok(None) => {}
            Err(why) => {
                refusal.get_or_insert((
                    round,
                    match why {
                        "no-reviewed-head" | "head-mismatch" => why,
                        _ => "prompt-invalid",
                    },
                ));
            }
        };
    }
    refusal.map_or(Ok(None), Err)
}

/// Resolve and verify the original checkout before either the claim or its exec.
pub(crate) fn worktree(host: &dyn Host, rec: &Record, head: &str) -> Result<PathBuf, &'static str> {
    let cwd = rec
        .str("cwd")
        .and_then(|cwd| Path::new(cwd).canonicalize().ok())
        .ok_or("worktree-missing")?;
    let expected = rec.resume_str("worktree").ok_or("worktree-replaced")?;
    match host.worktree_id(&cwd) {
        None => return Err("worktree-missing"),
        Some(actual) if actual != expected => return Err("worktree-replaced"),
        Some(_) => {}
    }
    match host.git_head(&cwd) {
        None => return Err("worktree-missing"),
        Some(current) if current != head => return Err("worktree-moved"),
        Some(_) => {}
    }
    match host.worktree_clean(&cwd) {
        Some(true) => Ok(cwd),
        Some(false) => Err("worktree-dirty"),
        None => Err("worktree-unreadable"),
    }
}
