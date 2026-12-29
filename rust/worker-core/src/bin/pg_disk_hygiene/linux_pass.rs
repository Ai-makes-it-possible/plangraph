//! The Linux filesystem cleanup pass and its diagnostic readbacks.
pub(super) use super::release::ReleasePolicy;
use super::*;
#[path = "options.rs"]
mod options;
#[path = "stages.rs"]
mod stages;
use options::Options;
use pg_worker_core::{
    cargo_build_target::{BuildRoot, Sample},
    disk_hygiene::{self, Candidate, Guards, HygieneInventory, ReclaimChecks},
    disk_hygiene_drive, hygiene_watchdog as watchdog,
};
use std::cell::{Cell, RefCell};

#[allow(clippy::too_many_arguments)]
/// Execute a cleanup pass and record process inventory faults and advisories.
pub(super) fn execute_with(
    args: &[String],
    release: ReleasePolicy,
    state: &Path,
    home: &Path,
    unit_dir: &Path,
    mounts: Vec<PathBuf>,
    writer_roots: &[PathBuf],
    budget: &Budget<'_>,
    started: Duration,
    inventory: impl Fn(Instant) -> io::Result<HygieneInventory>,
    sample: impl Fn(&Path) -> io::Result<disk_runtime::DiskSpace> + Send + Sync + 'static,
    caches: impl FnOnce() -> io::Result<(Vec<PathBuf>, Vec<PathBuf>, Option<PathBuf>)>,
    build: (Vec<BuildRoot>, Vec<Sample>),
) -> io::Result<HygieneReport> {
    let Options {
        repo,
        pins,
        mut roots,
        tmp_root,
        shm_root,
        apply,
        thresholds,
        cap,
    } = Options::parse(args)?;
    let apply = apply && release.permits_delete(state)?;
    let mut report = HygieneReport::new(started, !apply);
    let drives = disk_hygiene_drive::configured()?;
    let mut pressure_targets = disk_hygiene_drive::Targets::for_drives(&drives);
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
        report.missing_run_records += usize::from(reason == Guards::MISSING_RUN_RECORD);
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
        if std::fs::read_dir(&path).is_err() {
            report.keep_boundary(path.clone(), "root_unavailable");
        }
        *root = path;
        true
    });
    let (mut scratch, mut shared, mut shm) = caches()?;
    if let Some(targets) = &mut pressure_targets {
        targets.include_shared(&shared, &mounted, &skipped);
    }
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
    let reader_fault = RefCell::new(None);
    let unreadable = RefCell::new(std::collections::BTreeMap::new());
    let inventory = |end| {
        inventory(end)
            .inspect(|rows| {
                unreadable
                    .borrow_mut()
                    .extend(rows.unreadable_processes.clone());
            })
            .inspect_err(|error| {
                // A read that ran out of time says nothing about the reader.
                if error.kind() != io::ErrorKind::TimedOut {
                    *reader_fault.borrow_mut() = Some(error.to_string());
                }
            })
    };
    let tick = (budget.clock)();
    let initial = inventory(budget.start + budget.rank_for);
    let census_inventory = initial.as_ref().cloned().map_err(io::Error::kind);
    let inventory_seconds = (budget.clock)().duration_since(tick).as_secs_f64();
    watchdog::stage("discovery");
    let mut candidates = layout.discover_with_build_mounts(
        &mut report,
        budget,
        thresholds,
        &sample,
        initial.as_ref().ok(),
        (&mounted, &skipped),
        legacy_primary.as_deref(),
        Some(state),
        writer_roots,
        pressure_targets.as_mut(),
    )?;
    let cutoff = SystemTime::now() - disk_hygiene::HYGIENE_IDLE;
    for candidate in &mut candidates {
        candidate.enforce_age_floor(cutoff);
    }
    let stage = stages::Stage {
        budget,
        state,
        pins: &pins,
        cutoff,
        apply,
        run_folders: stages::run_folders(state),
        writer_roots,
    };
    candidates.retain(|item| !stage.goes_with_run(&item.path));
    let free = move |path: &Path| Ok(sample(path)?.validate()?.free);
    let readable = initial.as_ref().err();
    if readable.is_none_or(|error| error.kind() == io::ErrorKind::TimedOut) {
        stage.work_copies(&mut report, inventory, &free);
    }
    let initial = RefCell::new(Some(initial));
    let first_then_fresh = |end| {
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
        if !item.is_hand_writer_output()
            && pg_worker_core::automatic_reap::overlaps_hand_writer_root(&item.path, writer_roots)
        {
            Some("hand_writer_root")
        } else if guards.pin_protects(&item.scope) || unit_pins.pin_protects(&item.scope) {
            Some("pinned")
        } else if guards.protects(&item.scope) {
            Some("busy")
        } else {
            None
        }
    };
    // Ranking can share a snapshot. Publishers can change any of these files within the interval,
    // including replacing an existing record, so the final guard reloads their contents.
    let loaded = RefCell::new(None);
    let runs = disk_hygiene::RunIndex::default();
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
            None => layout.protection_indexed(item, state, end, &runs),
        }
    };
    let final_protection = |item: &Candidate, end| {
        if let Some(reason) = layout.protection(item, state, end)? {
            return Ok(Some(reason));
        }
        Ok(is_protected(item, &load()?))
    };
    if let Some(targets) = pressure_targets {
        watchdog::stage("drive_pressure");
        let checks = ReclaimChecks {
            protection: &final_protection,
            inventory: &inventory,
            space: &free,
        };
        let handled = targets.reclaim(&drives, &mut report, state, budget, &checks);
        candidates.retain(|item| {
            !handled.iter().any(|root| item.path.starts_with(root))
                && (apply || !report.summary.projected.covers(&item.path))
        });
        if apply {
            report.sample_devices(&free);
        }
    }
    let checks = ReclaimChecks {
        protection: &protection,
        inventory: &first_then_fresh,
        space: &free,
    };
    watchdog::stage("reclaim");
    let mut finished = Ok(());
    let usable = disk_hygiene::reclaim_in_order(
        &mut report,
        candidates,
        budget,
        &checks,
        &final_protection,
        Some(state),
        &mut |report| {
            let in_unit = |tree: &Path| {
                let (_, units) = load()?;
                Ok(Guards {
                    pinned: units,
                    live: vec![],
                }
                .pin_protects(tree))
            };
            finished = stage.finished_runs(report, inventory, &managed, in_unit, &free);
            watchdog::stage("reclaim");
        },
    );
    finished?;
    let usable = Cell::new(usable);
    report
        .stage_durations
        .insert("inventory", inventory_seconds);
    let end = budget.start + budget.pass_for;
    if usable.get() {
        report.sample_devices(&free);
        stage.maintenance(
            &mut report,
            &repo,
            &roots,
            thresholds,
            &usable,
            first_then_fresh,
            final_protection,
            &free,
        )?;
    }
    report.sample_devices(&free);
    // Reserve half the watchdog grace to finish the normal receipt.
    let (_, grace) = watchdog::times(budget.pass_for);
    disk_hygiene_drive::sample_final(&drives, &mut report, end + grace / 2, free);
    report.keep_timed_out();
    watchdog::stage("clone_census");
    disk_hygiene::count_clone_targets(
        &mut report,
        state,
        &roots,
        writer_roots,
        &census_inventory,
        budget,
    )?;
    report.sync_timing(budget);
    report.unreadable_processes = unreadable.into_inner();
    if let Some(fault) = reader_fault.take() {
        report.summary.alarm = true;
        if apply {
            report.summary.error.get_or_insert_with(|| fault.clone());
        }
        report.process_reader = Some(fault);
    }
    watchdog::stage("diagnostics");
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
    if let Err(error) = release.persist_preview(state, &report) {
        report.summary.error = Some(format!("deletion preview unavailable: {error}"));
    }
    Ok(report)
}
