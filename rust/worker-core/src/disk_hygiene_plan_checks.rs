//! The first protection check of each candidate, in its own window, and what a failed check
//! means: one candidate kept, or a protection source that every candidate depends on.
use super::{cursor::Cursor, Candidate, Ranked, ReclaimChecks};
use crate::disk_hygiene::{display_path, HygieneInventory, Report};
use std::{
    fmt, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Debug)]
struct SourceFailed(io::Error);

impl fmt::Display for SourceFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for SourceFailed {}

/// Mark the failure of a protection source that concerns every candidate: it ends the pass.
pub fn source_failed(error: io::Error) -> io::Error {
    io::Error::new(error.kind(), SourceFailed(error))
}

/// Whether a check failed on a shared source and not on its own candidate.
pub(super) fn is_source_failure(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<SourceFailed>())
}

/// Keep the one candidate whose check failed and name it with its error.
pub(super) fn keep_failed(path: &Path, error: &io::Error, summary: &mut Report) -> &'static str {
    summary.skipped.push(format!(
        "{}: protection check failed: {error}",
        display_path(path)
    ));
    if error.kind() == io::ErrorKind::TimedOut {
        "check_timed_out"
    } else {
        "check_failed"
    }
}

/// The deadline of one candidate's check inside its stage.
pub(super) fn check_end(stage_end: Instant, now: Instant, each: Duration) -> Instant {
    stage_end.min(now + each)
}

/// Path order, starting after the candidate the previous cut pass reached.
fn check_order(rows: &[(Candidate, Ranked)], after: Option<&[u8]>) -> Vec<usize> {
    let key = |index: &usize| rows[*index].0.path.as_os_str().as_bytes();
    let mut order: Vec<_> = (0..rows.len()).collect();
    order.sort_by(|a, b| key(a).cmp(key(b)));
    if let Some(after) = after {
        let split = order.partition_point(|index| key(index) <= after);
        order.rotate_left(split);
    }
    order
}

/// Check candidates until the check window closes. One that is not reached stays `run_budget`
/// and is never removed. False when a shared protection source failed.
pub(super) fn check_candidates(
    rows: &mut [(Candidate, Ranked)],
    summary: &mut Report,
    budget: &super::Budget<'_>,
    checks: &ReclaimChecks<'_>,
    inventory: &HygieneInventory,
    state: Option<&Path>,
) -> bool {
    // SAFETY: geteuid takes no arguments.
    let uid = unsafe { libc::geteuid() };
    let now = budget.clock;
    let end = now() + budget.check_for;
    let before = Cursor::load(state, &mut summary.skipped);
    let mut reached: Option<PathBuf> = None;
    let mut cut = false;
    for (position, index) in check_order(rows, before.check_after.as_deref())
        .into_iter()
        .enumerate()
    {
        if now() >= end {
            cut = true;
            break;
        }
        let (item, row) = &mut rows[index];
        row.reason = match item.safe(uid) {
            Err(reason) => Some(reason),
            Ok(()) => {
                match (checks.protection)(item, check_end(end, now(), budget.check_each_for)) {
                    Ok(reason) => reason.or_else(|| {
                        inventory.blocking_reason(&item.scope, Path::new(""), &item.nested)
                    }),
                    Err(error) if is_source_failure(&error) => {
                        summary.error.get_or_insert_with(|| error.to_string());
                        return false;
                    }
                    Err(error) => Some(keep_failed(&item.path, &error, summary)),
                }
            }
        };
        row.checked = !matches!(row.reason, Some("check_timed_out" | "run_budget"));
        // A check the stage window cut short goes first next time, unless it had it all.
        if row.checked || position == 0 || now() < end {
            reached = Some(item.path.clone());
        }
    }
    let mut after = before.clone();
    match reached {
        Some(path) if cut => after.check_after = Some(path.as_os_str().as_bytes().to_vec()),
        _ if !cut => after.check_after = None,
        _ => (),
    }
    after.store(&before, state, &mut summary.skipped);
    true
}
