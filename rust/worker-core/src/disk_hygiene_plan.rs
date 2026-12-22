//! Device-scoped disk hygiene reclamation and its pressure outcomes.
use super::{display_path, HygieneReport, KeptPath};
use crate::host_link::{DISK_HYGIENE_BELOW_ALARM, DISK_HYGIENE_ZERO_PROGRESS};
pub use crate::shared_target::Candidate;
pub use budget::Budget;
pub use checks::source_failed;
use discovery::rank_slices;
pub use discovery::{FinalProof, Layout};
#[path = "disk_hygiene_plan_budget.rs"]
mod budget;
#[path = "disk_hygiene_plan_checks.rs"]
mod checks;
#[path = "disk_hygiene_plan_cursor.rs"]
mod cursor;
#[path = "disk_hygiene_plan_discovery.rs"]
mod discovery;
use crate::cargo_pool_trim::ArtifactWalk;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Ranked {
    measured: bool,
    checked: bool,
    walk: ArtifactWalk,
    pub reason: Option<&'static str>,
    work: usize,
    spent: Duration,
}

impl Ranked {
    pub fn estimate(&self) -> Option<u64> {
        self.measured.then_some(self.walk.bytes)
    }

    pub fn complete(&self) -> bool {
        self.walk.complete
    }
}

/// Rank provider-approved targets in round-robin slices, holding only the current target's lease.
pub fn rank_candidates(
    candidates: Vec<Candidate>,
    budget: &Budget<'_>,
) -> Vec<(Candidate, Ranked)> {
    let mut seen = BTreeSet::new();
    let mut rows: Vec<_> = candidates
        .into_iter()
        .filter(|item| seen.insert((item.path.clone(), item.identity)))
        .map(|item| (item, Ranked::default()))
        .collect();
    rank_slices(
        &mut rows,
        budget,
        budget.start + budget.rank_for,
        false,
        None,
    );
    rows
}

/// Continue incomplete measurements within the refresh budget and the overall pass deadline.
pub fn refresh_ranking(rows: &mut [(Candidate, Ranked)], budget: &Budget<'_>) {
    refresh_with_lease(rows, budget, budget.start + budget.pass_for, None);
}

fn refresh_with_lease(
    rows: &mut [(Candidate, Ranked)],
    budget: &Budget<'_>,
    stage_end: Instant,
    held: Option<&Path>,
) {
    for (_, row) in &mut *rows {
        row.work = 0;
        row.spent = Duration::ZERO;
    }
    let end = stage_end.min((budget.clock)() + budget.refresh_for);
    rank_slices(rows, budget, end, true, held);
}

impl HygieneReport {
    /// Detect and route real pressure regardless of the filesystem mutation policy.
    pub(crate) fn pressure_events(&mut self) -> Vec<Value> {
        let mut alerts = vec![];
        for row in self.devices.values() {
            let Some(free) = row.end_free_bytes else {
                continue;
            };
            let below_cleanup = free < row.cleanup_floor_bytes;
            let below_alarm = free < row.alarm_floor_bytes;
            self.summary.alarm |= below_alarm;
            let rule = match (below_cleanup, below_alarm, row.freed_bytes) {
                (true, _, 0) => Some((DISK_HYGIENE_ZERO_PROGRESS, row.cleanup_floor_bytes)),
                (_, true, 1..) => Some((DISK_HYGIENE_BELOW_ALARM, row.alarm_floor_bytes)),
                _ => None,
            };
            let mut kept: Vec<_> = self
                .kept
                .iter()
                .filter(|path| path.device == Some(row.device))
                .collect();
            if kept.is_empty() && (below_cleanup || rule.is_some()) {
                self.kept.push(KeptPath {
                    device: Some(row.device),
                    path: row.root.clone(),
                    bytes: None,
                    bytes_is_lower_bound: false,
                    reason: "no_candidates",
                });
                kept = self.kept.last().into_iter().collect();
            }
            if let Some((rule, floor)) = rule {
                self.summary.alarm = true;
                if rule == DISK_HYGIENE_ZERO_PROGRESS && !self.summary.dry_run {
                    self.summary.error.get_or_insert_with(|| {
                        self.process_reader.clone().unwrap_or_else(|| {
                            format!("disk hygiene zero progress on {}", display_path(&row.mount))
                        })
                    });
                }
                kept.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
                kept.truncate(5);
                alerts.push(json!({"rule": rule, "device": row.device, "mount": display_path(&row.mount), "end_free_bytes": free,
                    "floor_bytes": floor, "freed_bytes": row.freed_bytes, "observed_at": row.observed_at, "kept": kept, "process_reader": self.process_reader}));
            }
        }
        alerts
    }
}

/// Fresh protection, process and space samples are supplied by the invocation.
pub struct ReclaimChecks<'a> {
    pub protection: &'a dyn Fn(&Candidate, Instant) -> io::Result<Option<&'static str>>,
    pub inventory: &'a dyn Fn(Instant) -> io::Result<super::HygieneInventory>,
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
    let now = budget.clock;
    let begin = now();
    let initial = (checks.inventory)(begin + budget.rank_for);
    report
        .stage_durations
        .insert("inventory", now().duration_since(begin).as_secs_f64());
    let mut seen = BTreeSet::new();
    let mut rows: Vec<_> = candidates
        .into_iter()
        .filter(|item| seen.insert(item.path.clone()))
        .map(|item| {
            let row = Ranked {
                reason: Some("run_budget"),
                ..Ranked::default()
            };
            (item, row)
        })
        .collect();
    let tick = now();
    let mut usable = match &initial {
        Ok(inventory) => checks::check_candidates(
            &mut rows,
            &mut report.summary,
            budget,
            checks,
            inventory,
            state,
        ),
        // Every candidate is then kept as probe_unavailable; the report names why.
        Err(error) => {
            report.summary.alarm = true;
            let reason = format!("process inventory unavailable: {error}");
            report.process_reader.get_or_insert(reason);
            false
        }
    };
    report
        .stage_durations
        .insert("checking", now().duration_since(tick).as_secs_f64());
    let apply = !report.summary.dry_run;
    let mut proof: Option<FinalProof> = None;
    let mut free: std::collections::BTreeMap<_, _> = report
        .devices
        .iter()
        .map(|(&device, row)| (device, row.start_free_bytes))
        .collect();
    let mut scanned = Duration::ZERO;
    let mut attempted = Duration::ZERO;
    let mut removed = BTreeSet::new();
    // Reclamation's window opens when the first ranking is done.
    let mut reclaim_start = now();
    // Revisit maintenance after its profile proofs have made more variants eligible.
    for (first, maintenance) in [(true, false), (false, false), (false, true), (false, true)] {
        if !usable {
            break;
        }
        let tick = now();
        if !first {
            let end = (tick + budget.refresh_for).min(reclaim_start + budget.pass_for);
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
                .map(|item| (item, Ranked::default()))
                .collect();
            rows.extend(variants);
        }
        if first {
            rank_slices(&mut rows, budget, tick + budget.rank_for, false, None);
            reclaim_start = now();
        } else {
            refresh_with_lease(
                &mut rows,
                budget,
                reclaim_start + budget.pass_for,
                proof.as_ref().map(|held| held.item.lease_root.as_path()),
            );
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
        let end = reclaim_start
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
            if available >= device.cleanup_floor_bytes {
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
            // A proof retained for a row that was skipped since must not remove for another.
            if proof
                .as_ref()
                .is_some_and(|held| held.item.path != item.path)
            {
                proof = None;
            }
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
            for (other, rank) in &mut rows {
                if other.path.starts_with(&scope) {
                    rank.walk.close_streams();
                }
            }
            let (item, row) = &mut rows[idx];
            let result = proof.as_ref().unwrap().remove(
                apply,
                state,
                || {
                    if now() >= end {
                        return Ok(false);
                    }
                    let inventory = match (checks.inventory)(end) {
                        Ok(inventory) => inventory,
                        Err(error) => {
                            // Running out of the window is not a failed reader.
                            usable = error.kind() == io::ErrorKind::TimedOut && now() >= end;
                            return Ok(false);
                        }
                    };
                    let mut lease = item.lease_root.as_os_str().to_os_string();
                    let suffix = [".plangraph-lock", "/.lease"];
                    lease.push(suffix[usize::from(item.selector_scratch)]);
                    if let Some(reason) =
                        inventory.blocking_reason(&item.scope, Path::new(&lease), &item.nested)
                    {
                        row.reason = Some(reason);
                        return Ok(false);
                    }
                    if now() >= end {
                        return Ok(false);
                    }
                    row.checked = true;
                    let checked_by = checks::check_end(end, now(), budget.check_each_for);
                    match final_protection(item, checked_by) {
                        Ok(None) => (),
                        Ok(reason) => {
                            row.reason = reason;
                            return Ok(false);
                        }
                        Err(error) if checks::is_source_failure(&error) => {
                            report
                                .summary
                                .error
                                .get_or_insert_with(|| error.to_string());
                            usable = false;
                            return Ok(false);
                        }
                        Err(error) => {
                            row.reason =
                                Some(checks::keep_failed(&item.path, &error, &mut report.summary));
                            return Ok(false);
                        }
                    }
                    Ok(now() < end)
                },
                || budget.before_unlink(end),
            );
            match result {
                Ok(None) if !usable || now() >= end => break,
                Ok(None) => {
                    row.reason.get_or_insert("unsafe");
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
    let mut coverage = crate::disk_hygiene::Coverage {
        found: rows.len(),
        checked: rows.iter().filter(|(_, row)| row.checked).count(),
        removed: removed.len(),
        kept_by_time: 0,
    };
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
        coverage.kept_by_time += usize::from(matches!(reason, "run_budget" | "check_timed_out"));
        report.kept.push(KeptPath {
            device: Some(item.identity.0),
            path: item.path,
            bytes: row.measured.then_some(row.walk.bytes),
            bytes_is_lower_bound: !row.walk.complete && row.measured,
            reason,
        });
    }
    report.coverage = Some(coverage);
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
