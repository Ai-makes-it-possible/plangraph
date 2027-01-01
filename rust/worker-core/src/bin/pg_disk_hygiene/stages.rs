//! The stages of a pass besides reclamation: ended clones, finished runs and cache sweeps.
use super::*;
use pg_worker_core::{disk_hygiene::Report, work_copies};
use std::os::unix::fs::MetadataExt;

/// What every stage of one pass shares.
pub(super) struct Stage<'a> {
    pub budget: &'a Budget<'a>,
    pub state: &'a Path,
    pub pins: &'a Path,
    pub cutoff: SystemTime,
    pub apply: bool,
    /// Run output goes without its final head on an origin ref (`--force`).
    pub force: bool,
    /// Checkouts that are judged and removed whole, never cache by cache.
    pub run_folders: Vec<PathBuf>,
    pub writer_roots: &'a [PathBuf],
}

/// The run records' folder and the checkouts the registry records for a run.
pub(super) fn run_folders(state: &Path) -> Vec<PathBuf> {
    // An unreadable registry is reported by the clone stage.
    let mut folders = work_copies::run_checkouts().unwrap_or_default();
    folders.extend(state.join("runs").canonicalize().ok());
    folders
}

impl Stage<'_> {
    /// The end of the whole pass.
    fn end(&self) -> Instant {
        self.budget.start + self.budget.pass_for
    }

    /// Keep hand-writer checkouts out of the generic whole-checkout removers.
    fn protects_hand_writer(&self, path: &Path) -> bool {
        pg_worker_core::automatic_reap::overlaps_hand_writer_root(path, self.writer_roots)
    }

    /// Whether `path` is inside a run folder.
    fn in_run_folder(&self, path: &Path) -> bool {
        self.run_folders.iter().any(|run| path.starts_with(run))
    }

    /// Whether `path` is a Python cache that goes only with its whole run folder.
    pub fn goes_with_run(&self, path: &Path) -> bool {
        let name = path.file_name().and_then(|name| name.to_str());
        matches!(name, Some("__pycache__" | ".pytest_cache")) && self.in_run_folder(path)
    }

    /// Remove the clones the registry records as ended or merged, largest first.
    pub fn work_copies(
        &self,
        report: &mut HygieneReport,
        inventory: impl Fn(Instant) -> io::Result<HygieneInventory>,
        free: impl Fn(&Path) -> io::Result<u64>,
    ) {
        watchdog::stage("work_copies");
        let (end, clock) = (self.end(), self.budget.clock);
        let mut removed = false;
        let copies = work_copies::reap_disposable(
            Some(self.state),
            end,
            self.apply,
            |tree| {
                Ok(!self.protects_hand_writer(tree)
                    && disk_hygiene::idle_tree(tree, self.cutoff, end)?
                    && copies::guard(end, clock, self.pins, self.state, &inventory)(tree)?)
            },
            &|| self.budget.before_unlink(end),
            |path, bytes| {
                removed = true;
                watchdog::freed(bytes);
                let device = path.parent().and_then(|parent| parent.metadata().ok());
                freed_on(report, device.map(|meta| meta.dev()), bytes);
            },
        );
        if removed {
            report.sample_devices(free);
        }
        match copies {
            Ok(copies) => merge(report, copies),
            Err(error) => report
                .summary
                .skipped
                .push(format!("disposable work-copy cleanup unavailable: {error}")),
        }
    }

    /// Remove the checkouts of terminal runs.
    pub fn finished_runs(
        &self,
        report: &mut HygieneReport,
        inventory: impl Fn(Instant) -> io::Result<HygieneInventory>,
        managed: &[PathBuf],
        referenced_by_unit: impl Fn(&Path) -> io::Result<bool>,
        free: impl Fn(&Path) -> io::Result<u64>,
    ) -> io::Result<()> {
        watchdog::stage("finished_runs");
        let end = self.end();
        let (maintenance, freed) = disk_hygiene::sweep_finished_runs_forced(
            self.state,
            self.pins,
            SystemTime::now(),
            end,
            self.apply,
            inventory,
            managed,
            |path| {
                if self.protects_hand_writer(path) {
                    Ok(true)
                } else {
                    referenced_by_unit(path)
                }
            },
            &|| self.budget.before_unlink(end),
            self.force,
        )?;
        if maintenance.freed_bytes != 0 {
            for (id, bytes) in freed {
                freed_on(report, Some(id), bytes);
            }
            report.sample_devices(free);
        }
        merge(report, maintenance);
        Ok(())
    }

    /// Sweep the caches of the worktrees below each root whose device still needs room.
    #[allow(clippy::too_many_arguments)]
    pub fn maintenance(
        &self,
        report: &mut HygieneReport,
        repo: &Path,
        roots: &[PathBuf],
        thresholds: disk_hygiene::StatedThresholds,
        usable: &Cell<bool>,
        inventory: impl Fn(Instant) -> io::Result<HygieneInventory>,
        final_protection: impl Fn(&Candidate, Instant) -> io::Result<Option<&'static str>>,
        free: impl Fn(&Path) -> io::Result<u64> + Copy,
    ) -> io::Result<()> {
        watchdog::stage("maintenance");
        let end = self.end();
        for root in roots {
            let id = root.metadata()?.dev();
            let Some(device) = report.devices.get_mut(&id) else {
                continue;
            };
            let floor = Some(device.cleanup_floor_bytes);
            let at_floor = device.start_free_bytes < floor && device.end_free_bytes >= floor;
            if at_floor || device.end_free_bytes.is_none() {
                continue;
            }
            if (self.budget.clock)() >= end {
                report.summary.timed_out.push((root.clone(), None));
                continue;
            }
            let late = RefCell::new(Vec::new());
            let maintenance = disk_hygiene::sweep_checked_in(
                repo,
                root,
                &Guards::default(),
                SystemTime::now(),
                u64::MAX,
                thresholds.or(Default::default()),
                self.apply,
                Some(self.state),
                Some(end),
                &|| self.budget.before_unlink(end),
                |tree| {
                    if self.in_run_folder(tree) || self.protects_hand_writer(tree) {
                        return Ok(false);
                    }
                    let item = Candidate::new(tree.to_path_buf(), root.clone(), SystemTime::now())?;
                    if !usable.get() || (self.budget.clock)() >= end {
                        return Ok(false);
                    }
                    let judged = (|| {
                        let facts = inventory(end).inspect_err(|error| {
                            usable.set(error.kind() == io::ErrorKind::TimedOut);
                        })?;
                        Ok(disk_hygiene::idle_tree(tree, self.cutoff, end)?
                            && !facts.blocks(tree)
                            && final_protection(&item, end)?.is_none()
                            && (!self.apply || tree.to_str().is_some()))
                    })();
                    judged.or_else(|error: io::Error| match error.kind() {
                        io::ErrorKind::TimedOut => {
                            late.borrow_mut().push((tree.to_path_buf(), None));
                            Ok(false)
                        }
                        _ => Err(error),
                    })
                },
            )?;
            device.freed_bytes = device.freed_bytes.saturating_add(maintenance.freed_bytes);
            report.summary.timed_out.extend(late.into_inner());
            let freed = maintenance.freed_bytes;
            merge(report, maintenance);
            watchdog::freed(freed);
            if freed > 0 {
                report.sample_devices(free);
            }
        }
        Ok(())
    }
}

/// Count freed bytes on their device, or on the pass when the device is not one it watches.
fn freed_on(report: &mut HygieneReport, device: Option<u64>, bytes: u64) {
    let total = match device.and_then(|id| report.devices.get_mut(&id)) {
        Some(row) => &mut row.freed_bytes,
        None => &mut report.summary.freed_bytes,
    };
    *total = total.saturating_add(bytes);
}

/// Take what a stage reported into the pass report.
fn merge(report: &mut HygieneReport, stage: Report) {
    report.summary.projected.extend(stage.projected);
    report.summary.actions.extend(stage.actions);
    report.summary.skipped.extend(stage.skipped);
    report.summary.timed_out.extend(stage.timed_out);
    report.budget_exhausted |= stage.budget_exhausted;
}
