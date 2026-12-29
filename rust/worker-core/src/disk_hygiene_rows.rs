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

/// Interleave each target protection probe with a measurement slice so slow probes leave progress.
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
    let mut seen = BTreeSet::new();
    candidates.retain(|item| seen.insert(item.path.clone()));
    scan.order(&mut candidates, initial.is_ok());
    let targets = candidates.iter().take_while(|item| is_target(item)).count();
    let mut rows = Vec::with_capacity(candidates.len());
    let mut target_entries = budget.rank_entries;
    for (index, item) in candidates.into_iter().enumerate() {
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
        let mut row = Ranked {
            late,
            reason,
            target: index < targets,
            cached: scan.unchanged(&item.path),
            wrapped: if index < targets {
                scan.target_reached(&item.path)
            } else {
                scan.passed(&item.path)
            },
            hint: scan.hint(&item.path),
            ..Ranked::default()
        };
        if row.target
            && !row.late
            && row.reason.is_none()
            && row.cached.is_none()
            && target_entries != 0
            && now() < ranking_end
        {
            rank::rank_candidate(
                &mut row,
                &item,
                budget,
                uid,
                ranking_end,
                &mut target_entries,
                false,
            );
        }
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

/// Keep measurements and advance only when the initial process inventory allowed ranking.
pub(super) fn keep(
    scan: &mut Scan,
    rows: &[(Candidate, Ranked)],
    report: &mut HygieneReport,
    inventory_available: bool,
) {
    if report.summary.dry_run {
        return;
    }
    if inventory_available {
        scan.advance_targets(rows);
    }
    scan.record(rows);
    if let Err(error) = scan.save() {
        let row = format!("scan state not saved: {error}");
        report.summary.skipped.push(row);
    }
}
