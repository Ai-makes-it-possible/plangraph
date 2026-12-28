//! Build targets handed off by the normal shared-cache and pool providers.
use super::{parked, reclaim_drive, DriveLimits};
use crate::{
    cargo_build_target::{BuildRoot, Sample},
    disk_hygiene::{Budget, HygieneReport, ReclaimChecks, Report},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

/// Assign a path to its innermost configured mount, including the mount root itself.
pub(crate) fn owning_mount<'a>(
    path: &Path,
    mounts: impl Iterator<Item = &'a Path>,
) -> Option<&'a Path> {
    mounts
        .filter(|mount| path.starts_with(mount))
        .max_by_key(|mount| mount.components().count())
}

/// Targets handed over by the cleaner's existing pool and shared-cache discovery.
pub struct Targets {
    mounts: Vec<PathBuf>,
    paths: BTreeMap<PathBuf, bool>,
}

impl Targets {
    /// Capture only targets that can be considered by at least one configured drive.
    pub fn for_drives(drives: &[DriveLimits]) -> Option<Self> {
        (!drives.is_empty()).then(|| Self {
            mounts: drives.iter().map(|drive| drive.mount.clone()).collect(),
            paths: BTreeMap::new(),
        })
    }

    /// Record a trusted existing target.
    pub(crate) fn add(&mut self, path: PathBuf) {
        if self.participates(&path) {
            self.paths.entry(path).or_insert(false);
        }
    }

    /// Preserve explicit shared targets and test caches, including links onto verified mounts.
    pub fn include_shared(
        &mut self,
        shared: &[PathBuf],
        mounted: &[BuildRoot],
        skipped: &[Sample],
    ) {
        for path in shared {
            let Some(root) = crate::workspace_launch::resolved(path)
                .ok()
                .or_else(|| self.pending_shared_destination(path))
            else {
                continue;
            };
            if self.participates(&root)
                && !mounted
                    .iter()
                    .any(|build| !build.writable && root.starts_with(&build.mount))
                && !skipped
                    .iter()
                    .any(|build| build.mount.parent().is_some() && root.starts_with(&build.mount))
            {
                let linked = path.symlink_metadata().is_ok_and(|meta| meta.is_symlink());
                *self.paths.entry(root).or_default() |= linked;
            }
        }
    }

    /// A vacant link destination is admissible for recovery only if an output was parked there.
    pub(crate) fn pending_shared_destination(&self, path: &Path) -> Option<PathBuf> {
        let raw = path.parent()?.join(fs::read_link(path).ok()?);
        let root = raw.parent()?.canonicalize().ok()?.join(raw.file_name()?);
        (self.participates(&root) && parked::pending(&root).ok().flatten().is_some())
            .then_some(root)
    }

    /// Consider only roots strictly below their assigned mount for pressure cleanup.
    fn participates(&self, path: &Path) -> bool {
        owning_mount(path, self.mounts.iter().map(PathBuf::as_path))
            .is_some_and(|mount| path != mount)
    }

    /// Keep a configured target on the list if its original name was vacated by parking.
    pub(crate) fn recover_target(&mut self, original: &Path, report: &mut Report) {
        if self.participates(original) {
            match parked::pending(original) {
                Ok(Some(_)) => self.add(original.to_path_buf()),
                Ok(None) => (),
                Err(error) => report.skip_failed(original, "pressure parking: ", &error),
            }
        }
    }

    /// Discover interrupted cleanup of pool slots when a configured mount owns the pool root.
    pub(crate) fn recover_from_pool(
        &mut self,
        primary: &Path,
        pool: bool,
        reviews_only: bool,
        report: &mut Report,
    ) {
        if !pool {
            return;
        }
        let pool = match crate::cargo_pool::pool_root(primary) {
            Ok(pool) => pool,
            Err(error) => {
                report.skip_failed(primary, "pressure pool: ", &error);
                return;
            }
        };
        if owning_mount(&pool, self.mounts.iter().map(PathBuf::as_path)).is_none() {
            return;
        }
        if let Err(error) = self.recover_pool_slots(&pool, reviews_only, report) {
            report.skip_failed(&pool, "pressure parking: ", &error);
        }
    }

    /// Recover slots only through the pool's real parking directory.
    fn recover_pool_slots(
        &mut self,
        pool: &Path,
        reviews_only: bool,
        report: &mut Report,
    ) -> io::Result<()> {
        let folder = pool.join(parked::PARK);
        match folder.symlink_metadata() {
            Ok(meta) if meta.is_dir() && folder.canonicalize()? == folder => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
            Ok(_) => return Err(io::Error::other("unsafe pressure parking folder")),
        }
        for entry in fs::read_dir(folder)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    report.skip_failed(pool, "pressure parking: ", &error);
                    continue;
                }
            };
            let original = pool.join(entry.file_name());
            if crate::cargo_pool::pool_slot_name(&entry.file_name())
                && (!reviews_only || crate::cargo_pool::is_review_slot(&original))
            {
                self.recover_target(&original, report);
            }
        }
        Ok(())
    }

    /// Reclaim against the opted-in limits and retain every configured boundary for alerts.
    pub fn reclaim(
        self,
        drives: &[DriveLimits],
        report: &mut HygieneReport,
        state: &Path,
        budget: &Budget<'_>,
        checks: &ReclaimChecks<'_>,
    ) -> BTreeSet<PathBuf> {
        let end = budget.start + budget.pass_for;
        let mut handled = BTreeSet::new();
        for drive in drives {
            let matching = self.paths.iter().filter(|(path, _)| {
                owning_mount(path, self.mounts.iter().map(PathBuf::as_path))
                    == Some(drive.mount.as_path())
            });
            if let Err(error) = reclaim_drive(
                drive,
                matching.map(|(path, linked)| (path.as_path(), *linked)),
                report,
                state,
                end,
                checks.inventory,
                checks.protection,
                &|end| drive.sample_volume(end, checks.space),
                &|| budget.before_unlink(end),
                &mut handled,
            ) {
                if error.kind() == io::ErrorKind::TimedOut {
                    report
                        .summary
                        .skip_failed(&drive.mount, "pressure sample: ", &error);
                } else {
                    drive.record_error(report, error);
                }
            }
        }
        report.outer_drive_mounts = self.mounts;
        handled
    }
}

#[cfg(test)]
#[path = "disk_hygiene_drive_targets_tests.rs"]
mod tests;
