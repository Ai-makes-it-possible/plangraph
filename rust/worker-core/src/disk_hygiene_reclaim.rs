//! The removal rounds of a pass, each removal behind a final proof and a fresh protection read.
use super::{scan::Scan, *};
use rows::{
    close_streams, hand_writer_reason, keep, oldest_first, protected_rows, run_between, timed_out,
};
use std::collections::BTreeMap;
#[path = "disk_hygiene_rows.rs"]
pub(super) mod rows;

/// Fresh protection, process and space samples are supplied by the invocation.
pub struct ReclaimChecks<'a> {
    pub protection: &'a dyn Fn(&Candidate, Instant) -> io::Result<Option<&'static str>>,
    pub inventory: &'a dyn Fn(Instant) -> io::Result<crate::disk_hygiene::HygieneInventory>,
    pub space: &'a dyn Fn(&Path) -> io::Result<u64>,
}

/// Reclaim a ranked set with one final lease and a fresh free-space sample after each removal.
pub fn reclaim(
    report: &mut HygieneReport,
    candidates: Vec<Candidate>,
    budget: &Budget<'_>,
    checks: &ReclaimChecks<'_>,
) -> bool {
    reclaim_with_final_protection(report, candidates, budget, checks, checks.protection, None)
}

/// Reclaim using a protection probe that is refreshed at the removal boundary.
pub fn reclaim_with_final_protection(
    report: &mut HygieneReport,
    candidates: Vec<Candidate>,
    budget: &Budget<'_>,
    checks: &ReclaimChecks<'_>,
    final_protection: &dyn Fn(&Candidate, Instant) -> io::Result<Option<&'static str>>,
    state: Option<&Path>,
) -> bool {
    reclaim_in_order(
        report,
        candidates,
        budget,
        checks,
        final_protection,
        state,
        &mut |_| (),
    )
}

/// Reclaim targets first and run `after_targets` once before the first other removal.
/// What it measured, and where it stopped, is kept in `state` for the next pass.
pub fn reclaim_in_order(
    report: &mut HygieneReport,
    candidates: Vec<Candidate>,
    budget: &Budget<'_>,
    checks: &ReclaimChecks<'_>,
    final_protection: &dyn Fn(&Candidate, Instant) -> io::Result<Option<&'static str>>,
    state: Option<&Path>,
    after_targets: &mut dyn FnMut(&mut HygieneReport),
) -> bool {
    let now = budget.clock;
    let ranking_end = budget.start + budget.rank_for;
    let begin = now();
    let initial = (checks.inventory)(ranking_end);
    report
        .stage_durations
        .insert("inventory", now().duration_since(begin).as_secs_f64());
    // Out of time is not a broken reader: the candidates wait for the next pass.
    let mut usable = initial.as_ref().err().is_none_or(timed_out);
    // Every candidate is then kept as probe_unavailable; the report names why.
    if let Some(error) = initial.as_ref().err().filter(|_| !usable) {
        report.summary.alarm = true;
        let reason = format!("process inventory unavailable: {error}");
        report.process_reader.get_or_insert(reason);
    }
    let apply = !report.summary.dry_run;
    let hand_writer_apply = crate::automatic_reap::hand_writer_apply();
    let mut scan = Scan::load(state, report, false);
    let (mut rows, protected) =
        protected_rows(report, candidates, &initial, &mut scan, budget, checks);
    usable &= protected;
    let mut seen: BTreeSet<_> = rows.iter().map(|(item, _)| item.path.clone()).collect();
    let mut proof: Option<FinalProof> = None;
    let mut free: BTreeMap<_, _> = report
        .devices
        .iter()
        .map(|(&device, row)| (device, row.reclaim_free_bytes(apply)))
        .collect();
    let mut others_run = false;
    let mut scanned = Duration::ZERO;
    let mut attempted = Duration::ZERO;
    let mut removed = BTreeSet::new();
    // Revisit maintenance after its profile proofs have made more variants eligible.
    for (first, maintenance) in [(true, false), (false, false), (false, true), (false, true)] {
        if !usable {
            break;
        }
        let tick = now();
        if !first {
            let end = (tick + budget.refresh_for).min(budget.start + budget.pass_for);
            let variants: Vec<_> = rows
                .iter()
                .filter(|(item, row)| {
                    item.cap.is_some()
                        && !item.variant
                        && (matches!(row.reason, Some("young" | "unsafe" | "unrecognized"))
                            || (maintenance && item.review_order.is_some() && row.reason.is_none()))
                        && proof
                            .as_ref()
                            .is_none_or(|held| held.item.lease_root != item.lease_root)
                })
                .flat_map(|(item, _)| crate::cargo_pool::hygiene_variants(item, || now() < end))
                .filter(|item| seen.insert(item.path.clone()))
                .map(|item| {
                    let row = Ranked {
                        target: true,
                        ..Ranked::default()
                    };
                    (item, row)
                })
                .collect();
            rows.extend(variants);
        }
        if first {
            rank_slices(&mut rows, budget, ranking_end, false, None);
            // Kept now: the pass may be stopped before its end.
            keep(&mut scan, &rows, report);
        } else {
            refresh_with_lease(
                &mut rows,
                budget,
                proof.as_ref().map(|held| held.item.lease_root.as_path()),
            );
        }
        if !maintenance {
            oldest_first(&mut rows, budget);
        }
        if maintenance {
            // Keep the device-pressure order and the ordinary pool order. Only the legacy
            // review target's cap pass prefers its oldest eligible variants.
            let order = |item: &Candidate| {
                let device = report.devices.get(&item.identity.0)?;
                (device.start_free_bytes? >= device.cleanup_floor_bytes)
                    .then_some(item.review_order)
                    .flatten()
            };
            rows.sort_by(|(a, _), (b, _)| match (order(a), order(b)) {
                (Some(a_order), Some(b_order)) => a.scope.cmp(&b.scope).then(a_order.cmp(&b_order)),
                (Some(_), None) => std::cmp::Ordering::Greater,
                (None, Some(_)) => std::cmp::Ordering::Less,
                (None, None) => std::cmp::Ordering::Equal,
            });
        }
        scanned += now().duration_since(tick);
        if let Some(held) = &proof {
            if let Some(i) = rows
                .iter()
                .position(|(item, _)| item.path == held.item.path)
            {
                rows.swap(0, i);
            }
        }
        let end = budget.start
            + if first {
                budget.first_for
            } else {
                budget.pass_for
            };
        let tick = now();
        for idx in 0..rows.len() {
            if now() >= end {
                break;
            }
            let (item, row) = &rows[idx];
            let other = !row.target && row.reason.is_none();
            if other && !others_run && !removed.contains(&item.path) {
                others_run = true;
                proof = None;
                close_streams(&mut rows, None);
                run_between(report, &mut free, checks, after_targets);
            }
            let (item, row) = &mut rows[idx];
            if row.reason.is_some() || removed.contains(&item.path) {
                continue;
            }
            let id = item.identity.0;
            let Some(device) = report.devices.get_mut(&id) else {
                row.reason = Some("root_unavailable");
                continue;
            };
            let Some(available) = free[&id] else {
                row.reason = Some("probe_unavailable");
                continue;
            };
            let hot = device
                .start_free_bytes
                .is_some_and(|start| start < device.cleanup_floor_bytes);
            if available >= device.cleanup_floor_bytes
                && item.hand_writer_original.is_none()
                && !item.idle_clone_target_above_floor()
            {
                if hot || !item.maintenance {
                    row.reason = Some("floor_met");
                    continue;
                }
                if !maintenance {
                    continue;
                }
                row.reason =
                    crate::cargo_pool::hygiene_cap_failure(item, &report.summary.projected, || {
                        now() < end
                    });
                if row.reason.is_some() {
                    continue;
                }
            }
            if removed.iter().any(|path| item.path.starts_with(path)) {
                row.reason = Some("covered");
                continue;
            }
            if apply && item.hand_writer && !hand_writer_apply {
                row.reason = Some("hand_writer_report_only");
                continue;
            }
            // A proof left by a candidate marked at the deadline must not remove it now.
            proof = proof.filter(|held| held.item.path == item.path);
            let tested = (|| {
                if proof.is_none() {
                    proof = Some(FinalProof::begin(item.clone())?);
                }
                proof.as_mut().unwrap().advance(|| now() < end)
            })();
            match tested {
                Ok(false) => break,
                Err(reason) => {
                    row.reason = Some(reason);
                    proof = None;
                    continue;
                }
                Ok(true) => (),
            }
            // Close the measurement stream before process inventory observes this invocation's fds.
            let scope = item.scope.clone();
            close_streams(&mut rows, Some(&scope));
            let (item, row) = &mut rows[idx];
            let held = proof.as_ref().unwrap();
            let allowed = || {
                if now() >= end {
                    return Ok(false);
                }
                let inventory = match (checks.inventory)(end) {
                    Ok(inventory) => inventory,
                    Err(error) if timed_out(&error) => {
                        row.reason = Some("run_budget");
                        return Ok(false);
                    }
                    Err(_) => {
                        usable = false;
                        return Ok(false);
                    }
                };
                let mut lease = item.lease_root.as_os_str().to_os_string();
                let suffix = [".plangraph-lock", "/.lease"];
                lease.push(suffix[usize::from(item.selector_scratch)]);
                let blocked = if item.hand_writer_original.is_some() {
                    // A reference to parked output calls for restoration at the rename boundary.
                    None
                } else if item.hand_writer {
                    hand_writer_reason(
                        &inventory,
                        item,
                        Path::new(&lease),
                        &mut report.summary.skipped,
                    )
                } else {
                    inventory.blocking_reason(&item.scope, Path::new(&lease), &item.nested)
                };
                if let Some(reason) = blocked {
                    row.reason = Some(reason);
                    return Ok(false);
                }
                if item.hand_writer {
                    let Ok(free) = (checks.space)(&item.boundary) else {
                        row.reason = Some("drive_size_unavailable");
                        return Ok(false);
                    };
                    if free >= device.cleanup_floor_bytes
                        && item.hand_writer_original.is_none()
                        && !item.idle_clone_target_above_floor()
                    {
                        row.reason = Some("floor_met");
                        return Ok(false);
                    }
                    if item.hand_writer_short_age
                        && !crate::disk_pressure::Limits::configured()?.holds(free)
                    {
                        row.reason = Some("pressure_changed");
                        return Ok(false);
                    }
                }
                if now() >= end {
                    return Ok(false);
                }
                match final_protection(&held.item, end) {
                    Ok(None) => (),
                    Ok(reason) => {
                        row.reason = reason;
                        return Ok(false);
                    }
                    Err(error) if timed_out(&error) => {
                        row.reason = Some("run_budget");
                        return Ok(false);
                    }
                    Err(error) => {
                        report
                            .summary
                            .error
                            .get_or_insert_with(|| error.to_string());
                        usable = false;
                        return Ok(false);
                    }
                }
                Ok(now() < end)
            };
            let before_unlink = || budget.before_unlink(end);
            let result = if item.hand_writer {
                held.remove_hand_writer(apply, state, Some(end), allowed, before_unlink, |_| {
                    let inventory = (checks.inventory)(end)?;
                    // Checking the whole checkout also covers its parked output.
                    match inventory.hand_writer_blocking_reason(&item.scope, Path::new(""), &[]) {
                        Some("process_inventory_unreadable") => {
                            Err(inventory.hand_writer_inventory_error())
                        }
                        Some(reason) => Err(io::Error::other(reason)),
                        None => Ok(()),
                    }
                })
            } else {
                held.remove(apply, state, Some(end), allowed, before_unlink)
            };
            match result {
                Ok(None) if !usable || now() >= end => break,
                Ok(None) => {
                    row.reason.get_or_insert("unsafe");
                }
                Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                    row.reason = Some("run_budget");
                }
                Err(error) => {
                    row.reason = Some("remove_failed");
                    report
                        .summary
                        .skipped
                        .push(format!("{}: {error}", display_path(&item.path)));
                }
                Ok(Some(bytes)) => {
                    removed.insert(item.path.clone());
                    let kind = if item.cap.is_some() {
                        "pool_evict "
                    } else {
                        ""
                    };
                    report.summary.actions.push(format!(
                        "{} {kind}{} bytes={bytes}",
                        if apply { "removed" } else { "would-remove" },
                        display_path(&item.path)
                    ));
                    if apply {
                        device.freed_bytes = device.freed_bytes.saturating_add(bytes);
                        crate::hygiene_watchdog::freed(bytes);
                        let sample = (checks.space)(&device.root).map_err(|error| {
                            report
                                .summary
                                .error
                                .get_or_insert_with(|| error.to_string());
                        });
                        free.insert(id, sample.ok());
                    } else {
                        device.projected_bytes +=
                            report.summary.projected.project(&item.path, bytes);
                        free.insert(
                            id,
                            device
                                .start_free_bytes
                                .map(|start| start.saturating_add(device.projected_bytes)),
                        );
                    }
                    if first {
                        proof = None;
                        break;
                    }
                }
            }
            proof = None;
        }
        attempted += now().duration_since(tick);
    }
    if !others_run && usable {
        run_between(report, &mut free, checks, after_targets);
    }
    if usable && initial.as_ref().is_ok_and(|inv| inv.complete_for_hygiene()) {
        scan.advance(&rows);
    }
    keep(&mut scan, &rows, report);
    for (item, row) in rows {
        if removed.contains(&item.path) {
            continue;
        }
        let reason = if usable {
            row.reason.unwrap_or("run_budget")
        } else {
            "probe_unavailable"
        };
        report.budget_exhausted |= reason == "run_budget";
        report.kept.push(KeptPath {
            device: Some(item.identity.0),
            path: item.path,
            bytes: row.estimate(),
            bytes_is_lower_bound: !row.walk.complete && row.measured,
            reason,
        });
    }
    report
        .stage_durations
        .insert("scanning", scanned.as_secs_f64());
    report
        .stage_durations
        .insert("reclamation", attempted.as_secs_f64());
    report.first_removal_deadline_missed = apply
        && report.devices.values().any(|row| {
            row.start_free_bytes
                .is_some_and(|free| free < row.cleanup_floor_bytes)
        });
    report.sync_timing(budget);
    usable
}
