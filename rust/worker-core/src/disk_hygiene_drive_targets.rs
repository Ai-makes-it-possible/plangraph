//! Build targets handed off by the normal shared-cache and pool providers.
use super::{parked, reclaim_drive, DriveLimits};
use crate::{
    cargo_build_target::{BuildRoot, Sample},
    disk_hygiene::{Budget, HygieneReport, ReclaimChecks},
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
    pub(crate) fn recover_target(&mut self, original: &Path) -> io::Result<()> {
        if self.participates(original) && parked::pending(original)?.is_some() {
            self.add(original.to_path_buf());
        }
        Ok(())
    }

    /// Discover interrupted cleanup of pool slots whose original names are vacant.
    pub(crate) fn recover_from_pool(
        &mut self,
        primary: &Path,
        pool: bool,
        reviews_only: bool,
    ) -> io::Result<()> {
        if !pool {
            return Ok(());
        }
        let pool = crate::cargo_pool::pool_root(primary)?;
        if !self.participates(&pool) {
            return Ok(());
        }
        let folder = pool.join(parked::PARK);
        match folder.symlink_metadata() {
            Ok(meta) if meta.is_dir() && folder.canonicalize()? == folder => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
            Ok(_) => return Err(io::Error::other("unsafe pressure parking folder")),
        }
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let original = pool.join(entry.file_name());
            if crate::cargo_pool::pool_slot_name(&entry.file_name())
                && (!reviews_only || crate::cargo_pool::is_review_slot(&original))
            {
                self.recover_target(&original)?;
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
            let result = reclaim_drive(
                drive,
                matching
                    .clone()
                    .map(|(path, linked)| (path.as_path(), *linked)),
                report,
                state,
                end,
                checks.inventory,
                checks.protection,
                &|end| drive.sample(end),
                &|| budget.before_unlink(end),
            );
            match result {
                Ok(()) => {
                    let row = report.outer_drives.last().unwrap();
                    if row
                        .start_free_bytes
                        .is_some_and(|free| free < row.cleanup_floor_bytes)
                    {
                        handled.extend(matching.map(|(path, _)| path.clone()));
                    }
                }
                Err(error) => {
                    handled.extend(matching.map(|(path, _)| path.clone()));
                    drive.record_error(report, error);
                }
            }
        }
        report.outer_drive_mounts = self.mounts;
        handled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// Deduplicating the mounted primary must preserve a separately linked test target.
    #[test]
    fn mounted_shared_also_keeps_the_linked_test_target() {
        let home = tempfile::tempdir().unwrap();
        let mount = home.path().canonicalize().unwrap().join("work");
        let primary = mount.join("cargo-target");
        let test = mount.join("test-output");
        fs::create_dir_all(&primary).unwrap();
        fs::create_dir(&test).unwrap();
        let link = home.path().join("pg-target-po");
        symlink(&test, &link).unwrap();
        let mut targets = Targets::for_drives(&[DriveLimits {
            mount: mount.clone(),
            backing: None,
            alarm: None,
            cleanup: Some(23),
        }])
        .unwrap();
        targets.include_shared(
            &[primary.clone(), link.clone()],
            &[BuildRoot {
                mount,
                primary: primary.clone(),
                device: 0,
                inode: 0,
                writable: true,
            }],
            &[],
        );
        assert_eq!(
            targets.paths,
            BTreeMap::from([(primary, false), (test.clone(), true)])
        );
        let id = crate::disk_hygiene::file_identity(&test.metadata().unwrap());
        let end = || std::time::Instant::now() + std::time::Duration::from_secs(30);
        assert!(std::panic::catch_unwind(|| {
            parked::remove(&test, id, false, true, end(), &mut None, |_| {
                panic!("interrupt after parking")
            })
        })
        .is_err());
        assert!(!link.exists());
        assert_eq!(
            targets.pending_shared_destination(&link),
            Some(test.clone())
        );
        parked::remove(&test, id, true, true, end(), &mut None, |_| Ok(())).unwrap();
        assert!(
            link.is_dir(),
            "the next build must be able to resolve the configured alias"
        );
        assert!(parked::pending(&test).unwrap().is_none());
    }
}
