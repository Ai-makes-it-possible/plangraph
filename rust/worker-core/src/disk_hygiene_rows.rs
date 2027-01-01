//! The first protection round of a pass, and what the removal rounds share.
use super::*;

/// Whether a read ended because its time was over.
pub(super) fn timed_out(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::TimedOut
}

/// Keep the report's stable reason and attach the PID and name when its owner probe failed.
pub(super) fn hand_writer_reason(
    inventory: &crate::disk_hygiene::HygieneInventory,
    item: &Candidate,
    lease: &Path,
    skipped: &mut Vec<String>,
) -> Option<&'static str> {
    let reason = inventory.hand_writer_blocking_reason(&item.scope, lease, &item.nested);
    if reason == Some("process_inventory_unreadable") {
        skipped.push(format!(
            "{}: {}",
            display_path(&item.path),
            inventory.hand_writer_inventory_error()
        ));
    }
    reason
}

/// Order the candidates and ask each for its protection, measuring the targets first.
/// Returns the rows and whether every protection read could be used.
pub(super) fn protected_rows(
    report: &mut HygieneReport,
    mut candidates: Vec<Candidate>,
    initial: &io::Result<crate::disk_hygiene::HygieneInventory>,
    scan: &mut Scan,
    budget: &Budget<'_>,
    checks: &ReclaimChecks<'_>,
) -> (Vec<(Candidate, Ranked)>, bool) {
    // SAFETY: geteuid takes no arguments.
    let uid = unsafe { libc::geteuid() };
    let now = budget.clock;
    let ranking_end = budget.start + budget.rank_for;
    let mut usable = true;
    unique(&mut candidates);
    scan.order(
        &mut candidates,
        initial.as_ref().is_ok_and(|inv| inv.complete_for_hygiene()),
    );
    let targets = candidates.iter().take_while(|item| is_target(item)).count();
    let mut rows: Vec<(Candidate, Ranked)> = Vec::with_capacity(candidates.len());
    for (index, item) in candidates.into_iter().enumerate() {
        // Targets are measured before the other candidates are asked for protection.
        if index == targets {
            rank_slices(&mut rows, budget, ranking_end, false, None);
        }
        let mut late = false;
        let reason = match &initial {
            Ok(inv) => item.safe(uid).err().or_else(|| {
                let mut blocked = || {
                    if item.hand_writer_original.is_some() {
                        None
                    } else if item.hand_writer {
                        hand_writer_reason(inv, &item, Path::new(""), &mut report.summary.skipped)
                    } else {
                        inv.blocking_reason(&item.scope, Path::new(""), &item.nested)
                    }
                };
                late = now() >= ranking_end;
                if late {
                    return blocked();
                }
                match (checks.protection)(&item, ranking_end) {
                    Ok(reason) => reason.or_else(blocked),
                    Err(error) if timed_out(&error) => Some("run_budget"),
                    Err(error) => {
                        report
                            .summary
                            .error
                            .get_or_insert_with(|| error.to_string());
                        usable = false;
                        Some("probe_unavailable")
                    }
                }
            }),
            Err(error) if timed_out(error) => Some("run_budget"),
            Err(_) => Some("probe_unavailable"),
        };
        let row = Ranked {
            late,
            reason,
            target: index < targets,
            cached: scan.unchanged(&item.path),
            wrapped: scan.passed(&item, index < targets),
            ..Ranked::default()
        };
        rows.push((item, row));
    }
    (rows, usable)
}

/// Close the measurement streams below `scope`, or all of them.
pub(super) fn close_streams(rows: &mut [(Candidate, Ranked)], scope: Option<&Path>) {
    for (item, row) in rows {
        if scope.is_none_or(|scope| item.path.starts_with(scope)) {
            row.walk.close_streams();
        }
    }
}

/// Run the stage between the targets and the rest; sample again if it freed anything.
pub(super) fn run_between(
    report: &mut HygieneReport,
    free: &mut BTreeMap<u64, Option<u64>>,
    checks: &ReclaimChecks<'_>,
    stage: &mut dyn FnMut(&mut HygieneReport),
) {
    let before = freed(report);
    stage(report);
    if report.summary.dry_run || freed(report) == before {
        return;
    }
    for (device, row) in &report.devices {
        free.insert(*device, (checks.space)(&row.root).ok());
    }
}

/// Every byte the pass has freed so far.
fn freed(report: &HygieneReport) -> u64 {
    let devices = report.devices.values().map(|row| row.freed_bytes);
    devices.fold(report.summary.freed_bytes, u64::saturating_add)
}

/// Keep this pass's measurements for the next one.
pub(in crate::disk_hygiene::plan) fn keep(
    scan: &mut Scan,
    rows: &[(Candidate, Ranked)],
    report: &mut HygieneReport,
) {
    if report.summary.dry_run {
        return;
    }
    scan.record(rows);
    if let Err(error) = scan.save() {
        let row = format!("scan state not saved: {error}");
        report.summary.skipped.push(row);
    }
}

/// Keep the first candidate of each path, a stray target when any finding of the path says so.
pub(super) fn unique(candidates: &mut Vec<Candidate>) {
    let stray: BTreeSet<_> = candidates
        .iter()
        .filter(|item| item.stray_target)
        .map(|item| item.path.clone())
        .collect();
    let mut seen = BTreeSet::new();
    candidates.retain(|item| seen.insert(item.path.clone()));
    for item in candidates
        .iter_mut()
        .filter(|item| stray.contains(&item.path))
    {
        item.stray_target = true;
    }
}

/// The newest file date in the output under `path`, read within the entries and the time of
/// one candidate: a folder's own date moves only when its direct children do.
pub(super) fn newest_change(path: &Path, budget: &Budget<'_>) -> Option<std::time::SystemTime> {
    let end = (budget.clock)() + budget.candidate_for;
    let mut visits = 0usize;
    let mut within = |_: u64| {
        visits += 1;
        visits <= budget.candidate_entries && (budget.clock)() < end
    };
    crate::disk_hygiene::scan_until(path, &mut within)
        .ok()
        .map(|(_, newest)| newest)
}

/// Put the clone targets that are due for removal in the order of their age, oldest first,
/// keeping every other row where it is.
pub(super) fn oldest_first(rows: &mut Vec<(Candidate, Ranked)>, budget: &Budget<'_>) {
    let slots: Vec<usize> = (0..rows.len())
        .filter(|&n| rows[n].0.idle_clone_target() && rows[n].1.reason.is_none())
        .collect();
    if slots.len() < 2 {
        return;
    }
    // A folder whose newest file is not found within the budget goes last.
    let keys: std::collections::BTreeMap<usize, (bool, Option<std::time::SystemTime>)> = slots
        .iter()
        .map(|&n| {
            let newest = newest_change(&rows[n].0.path, budget);
            (n, (newest.is_none(), newest))
        })
        .collect();
    let mut by_age = slots.clone();
    by_age.sort_by_key(|&n| (keys[&n], n));
    let mut place: Vec<usize> = (0..rows.len()).collect();
    for (&slot, &n) in slots.iter().zip(&by_age) {
        place[n] = slot;
    }
    let mut tagged: Vec<_> = std::mem::take(rows).into_iter().zip(place).collect();
    tagged.sort_by_key(|(_, place)| *place);
    rows.extend(tagged.into_iter().map(|(row, _)| row));
}

#[cfg(test)]
#[path = "disk_hygiene_rows_tests.rs"]
mod tests;
