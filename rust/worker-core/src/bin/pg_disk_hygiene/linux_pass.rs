//! The Linux filesystem cleanup pass and its diagnostic readbacks.
use super::*;
use pg_worker_core::{
    cargo_build_target::{BuildRoot, Sample},
    disk_hygiene::{self, Candidate, Guards, HygieneInventory, ReclaimChecks, Thresholds},
};

#[allow(clippy::too_many_arguments)]
/// Execute a cleanup pass and record process inventory faults and advisories.
pub(super) fn execute_with(
    args: &[String],
    state: &Path,
    home: &Path,
    unit_dir: &Path,
    mounts: Vec<PathBuf>,
    writer_roots: &[PathBuf],
    budget: &Budget<'_>,
    started: Duration,
    inventory: impl Fn(Instant) -> io::Result<HygieneInventory>,
    sample: impl Fn(&Path) -> io::Result<disk_runtime::DiskSpace>,
    caches: impl FnOnce() -> io::Result<(Vec<PathBuf>, Vec<PathBuf>, Option<PathBuf>)>,
    build: (Vec<BuildRoot>, Vec<Sample>),
) -> io::Result<HygieneReport> {
    let (mut repo, mut pins) = (None, None);
    let mut roots = Vec::new();
    let (mut tmp_root, mut shm_root) = (None, None);
    let (mut apply, mut dry) = (false, false);
    let mut thresholds = Thresholds::default();
    let mut cap = pg_worker_core::cargo_pool::configured_cap_bytes();
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--alarm-free-bytes" | "--cleanup-free-bytes" | "--shared-target-cap-bytes" => {
                let value: u64 = args
                    .next()
                    .ok_or_else(|| io::Error::other("missing option value"))?
                    .parse()
                    .map_err(io::Error::other)?;
                match flag.as_str() {
                    "--alarm-free-bytes" => thresholds.alarm_free_bytes = value,
                    "--cleanup-free-bytes" => thresholds.cleanup_free_bytes = value,
                    _ => cap = value,
                }
            }
            "--apply" => apply = true,
            "--dry-run" => dry = true,
            "--repo" | "--root" | "--pins" | "--tmp-root" | "--shm-root" | "--state" => {
                let value = PathBuf::from(
                    args.next()
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| io::Error::other("missing option value"))?,
                );
                match flag.as_str() {
                    "--repo" => repo = Some(value),
                    "--root" => roots.push(value),
                    "--pins" => pins = Some(value),
                    "--tmp-root" => tmp_root = Some(value),
                    "--shm-root" => shm_root = Some(value),
                    _ => {}
                }
            }
            _ => return Err(io::Error::other("unknown option")),
        }
    }
    if apply && dry {
        return Err(io::Error::other("conflicting --apply --dry-run"));
    }
    let repo = repo.ok_or_else(|| io::Error::other("--repo required"))?;
    if roots.is_empty() {
        return Err(io::Error::other("--root required"));
    }
    let pins = pins.ok_or_else(|| io::Error::other("--pins required"))?;
    let thresholds = thresholds.validate()?;
    let mut report = HygieneReport::new(started, !apply);
    let (mounted, skipped) = build;
    for row in &skipped {
        let name = row.mount.display();
        let reason = row.reason.as_deref().unwrap_or_default();
        report.summary.skipped.push(format!("{name}: {reason}"));
        report.keep_boundary(row.mount.clone(), "root_unavailable");
    }
    let mut managed = Vec::new();
    for mount in mounts {
        let root = work_disks::worktree_root(&mount);
        if work_disks::mounted_space(&mount).is_ok() {
            managed.push(root.clone());
            roots.push(root);
        } else {
            report.keep_boundary(root, "root_unavailable");
        }
    }
    Guards::load_reporting(&pins, state, |run, reason| {
        report
            .summary
            .skipped
            .push(format!("{}: {reason}", run.to_string_lossy()));
    })?;
    let fast_checks =
        pg_worker_core::worktree::fast_check_state_dir(&repo).map_err(io::Error::other)?;
    roots.extend(
        [state.join("runs"), state.join("worktrees"), fast_checks]
            .into_iter()
            .filter(|path| path.is_dir()),
    );
    roots.retain_mut(|root| {
        let Ok(path) = root.canonicalize() else {
            report.keep_boundary(root.clone(), "root_unavailable");
            return false;
        };
        *root = path;
        true
    });
    let (mut scratch, mut shared, mut shm) = caches()?;
    let legacy_primary = shared.first().cloned();
    let affected = mounted
        .iter()
        .map(|row| &row.mount)
        .chain(skipped.iter().map(|row| &row.mount));
    for mount in affected.filter(|path| path.is_absolute() && path.parent().is_some()) {
        shared.retain(|path| !pg_worker_core::cargo_cache::under_roots(path, &[mount]));
    }
    // A scratch root named on the command line replaces the host's /tmp and /dev/shm alike.
    if let Some(root) = tmp_root {
        scratch = vec![root];
        shm = None;
    }
    shm = shm_root.or(shm);
    let repo = repo.canonicalize()?;
    let cache = disk_hygiene::Layout::cache_parent(home, None);
    let layout = disk_hygiene::Layout {
        repo: &repo,
        roots: &roots,
        scratch: &scratch,
        shared: &shared,
        home,
        cache: Some(&cache),
        shm: shm.as_deref(),
        cap,
    };
    // Report incomplete process evidence once per run.
    let reader_fault = std::cell::RefCell::new(None);
    let reader_notice = std::cell::RefCell::new(None);
    let unreadable_own_processes = std::cell::Cell::new(0);
    let inventory = |end| {
        inventory(end)
            .inspect(|rows| {
                unreadable_own_processes.set(
                    unreadable_own_processes
                        .get()
                        .max(rows.unreadable_own_processes),
                );
                if let Some(fault) = &rows.degraded {
                    reader_fault
                        .borrow_mut()
                        .get_or_insert_with(|| fault.clone());
                }
                if let Some(notice) = &rows.reader_notice {
                    reader_notice
                        .borrow_mut()
                        .get_or_insert_with(|| notice.clone());
                }
            })
            .inspect_err(|error| {
                *reader_fault.borrow_mut() = Some(error.to_string());
            })
    };
    let tick = (budget.clock)();
    let initial = inventory(budget.start + budget.rank_for);
    let inventory_seconds = (budget.clock)().duration_since(tick).as_secs_f64();
    let candidates = layout.discover_with_build_mounts(
        &mut report,
        budget,
        thresholds,
        &sample,
        initial.as_ref().ok(),
        (&mounted, &skipped),
        legacy_primary.as_deref(),
        Some(state),
        writer_roots,
    )?;
    let initial = std::cell::RefCell::new(Some(initial));
    let inventory = |end| {
        initial
            .borrow_mut()
            .take()
            .unwrap_or_else(|| inventory(end))
    };
    let load = || {
        let units = sweep_facts::unit_file_refs(unit_dir, home)?;
        // WorkingDirectory=%h protects the directory itself, leaving its descendants eligible.
        let units = units.into_iter().map(|r| r.path);
        let units = units.filter(|path| !home.starts_with(path)).collect();
        Ok::<_, io::Error>((Guards::load(&pins, state)?, units))
    };
    let is_protected = |item: &Candidate, (guards, units): &(Guards, Vec<PathBuf>)| {
        let unit_pins = Guards {
            pinned: units
                .iter()
                .filter(|path| item.boundary != repo || **path != repo)
                .cloned()
                .collect(),
            live: vec![],
        };
        if guards.pin_protects(&item.scope) || unit_pins.pin_protects(&item.scope) {
            Some("pinned")
        } else if guards.protects(&item.scope) {
            Some("busy")
        } else {
            None
        }
    };
    // Ranking can share a snapshot. Publishers can change any of these files within the interval,
    // including replacing an existing record, so the final guard reloads their contents.
    let loaded = std::cell::RefCell::new(None);
    let protection = |item: &Candidate, end| {
        let mut loaded = loaded.borrow_mut();
        let now = (budget.clock)();
        if loaded
            .as_ref()
            .is_none_or(|(at, _)| now.duration_since(*at) >= budget.refresh_for)
        {
            *loaded = Some((now, load()?));
        }
        match is_protected(item, &loaded.as_ref().unwrap().1) {
            Some(reason) => Ok(Some(reason)),
            None => layout.protection(item, state, end),
        }
    };
    let final_protection = |item: &Candidate, end| {
        if let Some(reason) = layout.protection(item, state, end)? {
            return Ok(Some(reason));
        }
        Ok(is_protected(item, &load()?))
    };
    let free = |path: &Path| sample(path).map(|space| space.free);
    let checks = ReclaimChecks {
        protection: &protection,
        inventory: &inventory,
        space: &free,
    };
    let usable = disk_hygiene::reclaim_with_final_protection(
        &mut report,
        candidates,
        budget,
        &checks,
        &final_protection,
        Some(state),
    );
    let usable = std::cell::Cell::new(usable);
    report
        .stage_durations
        .insert("inventory", inventory_seconds);
    report.sample_devices(free);
    let end = budget.start + budget.pass_for;
    if usable.get() {
        for root in &roots {
            use std::os::unix::fs::MetadataExt;
            let id = root.metadata()?.dev();
            let Some(device) = report.devices.get_mut(&id) else {
                continue;
            };
            let floor = Some(device.cleanup_floor_bytes);
            let at_floor = device.start_free_bytes < floor && device.end_free_bytes >= floor;
            if at_floor || device.end_free_bytes.is_none() || (budget.clock)() >= end {
                continue;
            }
            let maintenance = disk_hygiene::sweep_checked_in(
                &repo,
                root,
                &Guards::default(),
                SystemTime::now(),
                u64::MAX,
                thresholds,
                apply,
                Some(state),
                |tree| {
                    let item = Candidate::new(tree.to_path_buf(), root.clone(), SystemTime::now())?;
                    if !usable.get() || (budget.clock)() >= end {
                        return Ok(false);
                    }
                    let facts = inventory(end).inspect_err(|_| usable.set(false))?;
                    Ok(!facts.blocks(tree)
                        && final_protection(&item, end)?.is_none()
                        && (!apply || (tree.to_str().is_some() && budget.before_unlink(end))))
                },
            )?;
            device.freed_bytes = device.freed_bytes.saturating_add(maintenance.freed_bytes);
            report.summary.actions.extend(maintenance.actions);
            report.summary.skipped.extend(maintenance.skipped);
            if maintenance.freed_bytes > 0 {
                report.sample_devices(free);
            }
        }
    }
    if usable.get() && (budget.clock)() < end {
        let (maintenance, freed) = disk_hygiene::sweep_finished_runs_with_units(
            state,
            &pins,
            SystemTime::now(),
            end,
            apply,
            inventory,
            &managed,
            |tree| {
                let (_, units) = load()?;
                Ok(Guards {
                    pinned: units,
                    live: vec![],
                }
                .pin_protects(tree))
            },
        )?;
        if maintenance.freed_bytes != 0 {
            for (id, bytes) in freed {
                if let Some(device) = report.devices.get_mut(&id) {
                    device.freed_bytes = device.freed_bytes.saturating_add(bytes);
                }
            }
            report.sample_devices(free);
        }
        report.summary.actions.extend(maintenance.actions);
        report.summary.skipped.extend(maintenance.skipped);
    }
    if usable.get() && (budget.clock)() < end {
        use std::os::unix::fs::MetadataExt as _;
        let mut removed = false;
        let copies = pg_worker_core::work_copies::reap_disposable(
            Some(state),
            end,
            apply,
            copies::guard(end, budget.clock, &pins, state, inventory),
            |path, bytes| {
                removed = true;
                let device = path.parent().and_then(|parent| parent.metadata().ok());
                if let Some(row) = device.and_then(|meta| report.devices.get_mut(&meta.dev())) {
                    row.freed_bytes = row.freed_bytes.saturating_add(bytes);
                } else {
                    report.summary.freed_bytes = report.summary.freed_bytes.saturating_add(bytes);
                }
            },
        );
        if removed {
            report.sample_devices(free);
        }
        match copies {
            Ok(copies) => {
                report.summary.actions.extend(copies.actions);
                report.summary.skipped.extend(copies.skipped);
            }
            Err(error) => report
                .summary
                .skipped
                .push(format!("disposable work-copy cleanup unavailable: {error}")),
        }
    }
    report.sync_timing(budget);
    let unreadable_own_processes = unreadable_own_processes.get();
    if unreadable_own_processes != 0 {
        report.summary.skipped.push(format!(
            "{unreadable_own_processes} unreadable processes owned by the hygiene user"
        ));
    }
    if let Some(notice) = reader_notice.take() {
        report.summary.skipped.push(notice);
    }
    if let Some(fault) = reader_fault.take() {
        report.summary.alarm = true;
        if apply {
            report.summary.error.get_or_insert_with(|| fault.clone());
        }
        report.process_reader = Some(fault);
    }
    let diagnostic_start = (budget.clock)();
    if diagnostic_start < end {
        shared.extend(mounted.into_iter().map(|row| row.primary));
        pg_worker_core::disk_watermark::record_configured(
            state,
            roots,
            &shared,
            &scratch,
            &mut report,
            || (budget.clock)() < end,
        );
    }
    let elapsed = (budget.clock)().duration_since(diagnostic_start);
    report
        .stage_durations
        .insert("diagnostics", elapsed.as_secs_f64());
    Ok(report)
}
