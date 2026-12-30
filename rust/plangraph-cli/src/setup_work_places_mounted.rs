//! Check configured Cargo mounts without starting an admission or creating output directories.
use super::{check_boundary, check_output, same_directory, BuildLayout};
use pg_worker_core::{cargo_build_target::MountProbe, host_profile::Selection, work_disks};
use std::{env, ffi::OsStr, io, path::Path};

/// Native and release mount leases open the primary without following symlinks.
pub(super) fn check_mounted_primary(primary: &Path) -> Result<(), &'static str> {
    match primary.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err("invalid-mounted-cargo-primary"),
    }
}

/// Verify possible build candidates without sampling capacity or admitting a run.
pub(super) fn check_build(
    layout: &BuildLayout<'_>,
    mounts: Option<&OsStr>,
    selection: Selection,
    requires_site_target: bool,
    probe: &impl MountProbe,
    validate: impl Fn(&Path) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let pinned = if selection == Selection::Pinned {
        Some(
            mounts
                .and_then(|value| env::split_paths(value).next())
                .ok_or("build-placement-unavailable")?,
        )
    } else {
        None
    };
    let (roots, _) = work_disks::build_inventory_with(mounts, probe);
    let mut matches_site = !requires_site_target;
    let mut usable = false;
    for root in roots.into_iter().filter(|root| {
        root.writable
            && pinned
                .as_ref()
                .is_none_or(|mount| mount.as_os_str() == root.mount.as_os_str())
    }) {
        usable = true;
        check_boundary(&root.mount, layout.blocked, false)?;
        check_output(&root.primary, layout.blocked, layout.cleaners, probe)?;
        validate(&root.primary)?;
        matches_site = matches_site || same_directory(&root.primary, layout.site);
    }
    if !usable {
        return Err("build-placement-unavailable");
    }
    if !matches_site {
        return Err("effective-build-root-differs");
    }
    Ok(())
}

#[cfg(test)]
pub(super) struct FixtureProbe {
    pub(super) mounts: Vec<std::path::PathBuf>,
    pub(super) writable: bool,
}

#[cfg(test)]
impl MountProbe for FixtureProbe {
    fn mount_points(&self) -> io::Result<Vec<std::path::PathBuf>> {
        Ok(self.mounts.clone())
    }

    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        let device = self.mounts.iter().position(|mount| path.starts_with(mount));
        Ok((device.map_or(0, |index| index as u64 + 1), 0))
    }

    fn writable(&self, _: &Path, _: bool) -> bool {
        self.writable
    }

    fn sample(&self, _: &Path) -> io::Result<pg_worker_core::disk_runtime::DiskSpace> {
        panic!("configuration verification must not measure admission headroom")
    }
}
