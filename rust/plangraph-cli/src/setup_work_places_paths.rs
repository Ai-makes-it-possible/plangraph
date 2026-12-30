//! Work-place checks using the Cargo, cleanup and worktree placement readers.
use pg_worker_core::{
    automatic_reap::{overlaps_hand_writer_root, validate_hand_writer_root},
    cargo_build_target::{self, MountProbe},
    cargo_cache::{shared_target_from, under_roots},
    cargo_pool, work_disks, writer_start,
};
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// Check resolved Cargo or cleanup paths, including forbidden subdirectories of output roots.
pub(super) fn check_boundary(
    path: &Path,
    blocked: &[PathBuf],
    outputs: bool,
) -> Result<(), &'static str> {
    if blocked.iter().any(|base| {
        path.starts_with(base)
            || under_roots(path, &[base])
            || (outputs && (base.starts_with(path) || under_roots(base, &[path])))
    }) {
        return Err("must-not-grow");
    }
    Ok(())
}

/// Check the literal root contract used by cleanup and its managed-worktree exclusion.
pub(super) fn cleaner_directory(path: &Path, managed: &[PathBuf]) -> Result<(), &'static str> {
    validate_hand_writer_root(path).map_err(|_| "invalid-cleaner-root")?;
    if overlaps_hand_writer_root(path, managed)
        || managed
            .iter()
            .any(|root| under_roots(path, &[root]) || under_roots(root, &[path]))
    {
        return Err("managed-worktree-overlap");
    }
    Ok(())
}

/// Read the cleaner's colon-separated list, where an empty assignment disables scanning.
pub(super) fn cleaner_roots(value: Option<&OsStr>) -> impl Iterator<Item = PathBuf> + '_ {
    value
        .filter(|value| !value.is_empty())
        .into_iter()
        .flat_map(env::split_paths)
}

/// Resolve the legacy target with Cargo's expansion and relocated-cache checks.
pub(super) fn legacy_target(
    home: &Path,
    value: Option<&OsStr>,
    blocked: &[PathBuf],
) -> Result<PathBuf, &'static str> {
    // A relative override depends on the future checkout, so setup cannot prove its location.
    let primary = shared_target_from(value, home, Path::new(""))
        .map_err(|_| "build-placement-unavailable")?;
    if !primary.is_absolute() {
        return Err("checkout-relative-build-target");
    }
    cargo_build_target::native_directory(&primary).map_err(|_| "build-placement-unavailable")?;
    let placement = cargo_build_target::resolve_with(
        None,
        None,
        None,
        || Ok(primary),
        &writer_start::system_probe(),
    )
    .map_err(|_| "build-placement-unavailable")?;
    check_output(
        &placement.primary,
        blocked,
        &[],
        &writer_start::system_probe(),
    )?;
    Ok(placement.primary)
}

/// Check both of the output roots used by Cargo placement.
pub(super) fn check_output(
    primary: &Path,
    blocked: &[PathBuf],
    cleaners: &[&Path],
    probe: &impl MountProbe,
) -> Result<(), &'static str> {
    let pool = cargo_pool::pool_root(primary).map_err(|_| "build-placement-unavailable")?;
    let mounts = probe
        .mount_points()
        .map_err(|_| "build-mounts-unavailable")?;
    for path in [primary, pool.as_path()] {
        check_boundary(path, blocked, true)?;
        if under_roots(path, cleaners) {
            return Err("cargo-inside-writer-root");
        }
        if mounts
            .iter()
            .any(|mount| mount != path && under_roots(mount, &[path]))
        {
            return Err("nested-cargo-mount");
        }
    }
    Ok(())
}

/// Verify every writable build candidate without sampling capacity or admitting a run.
pub(super) fn check_build(
    site: &Path,
    mounts: Option<&OsStr>,
    blocked: &[PathBuf],
    cleaners: &[&Path],
    probe: &impl MountProbe,
) -> Result<(), &'static str> {
    let (roots, _) = work_disks::build_inventory_with(mounts, probe);
    let mut matches_site = false;
    let mut usable = false;
    for root in roots.into_iter().filter(|root| root.writable) {
        usable = true;
        check_boundary(&root.mount, blocked, false)?;
        check_output(&root.primary, blocked, cleaners, probe)?;
        matches_site |= under_roots(&root.primary, &[site]) && under_roots(site, &[&root.primary]);
    }
    if !usable {
        return Err("build-placement-unavailable");
    }
    if !matches_site {
        return Err("effective-build-root-differs");
    }
    Ok(())
}

/// Verify the existing directory and lock prerequisites without creating either one.
pub(super) fn check_write_target(path: &Path, probe: &impl MountProbe) -> Result<(), &'static str> {
    let directory = path
        .ancestors()
        .skip(1)
        .find(|ancestor| ancestor.is_dir())
        .ok_or("invalid-settings-target")?;
    if !probe.writable(directory, true) {
        return Err("settings-directory-not-writable");
    }
    // This component's fixed .env target uses the atomic writer's adjacent lock.
    let lock = path.with_extension("env.plangraph-lock");
    crate::atomic::regular(&lock).map_err(|_| "invalid-settings-lock")?;
    if lock.is_file() && !probe.writable(&lock, false) {
        return Err("invalid-settings-lock");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    struct FixtureProbe {
        mounts: Vec<PathBuf>,
        writable: bool,
    }

    impl MountProbe for FixtureProbe {
        fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
            Ok(self.mounts.clone())
        }

        fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
            Ok((u64::from(self.mounts.iter().any(|mount| mount == path)), 0))
        }

        fn writable(&self, _: &Path, _: bool) -> bool {
            self.writable
        }

        fn sample(&self, _: &Path) -> io::Result<pg_worker_core::disk_runtime::DiskSpace> {
            panic!("configuration verification must not measure admission headroom")
        }
    }

    /// A second valid mount can become the active destination and must be checked too.
    #[test]
    fn validates_alternate_build_mount_without_sampling() {
        let home = tempfile::tempdir().unwrap();
        let first = home.path().join("first");
        let alternate = home.path().join("alternate");
        for path in [&first, &alternate] {
            std::fs::create_dir(path).unwrap();
        }
        let mounts = env::join_paths([&first, &alternate]).unwrap();
        let probe = FixtureProbe {
            mounts: vec![first.clone(), alternate.clone()],
            writable: true,
        };
        let primary = first.join("plangraph/cargo-target");
        assert_eq!(
            check_build(&primary, Some(&mounts), &[], &[], &probe),
            Ok(())
        );
        assert_eq!(
            check_build(&primary, Some(&mounts), &[alternate], &[], &probe),
            Err("must-not-grow")
        );
    }
    /// A dry-run must refuse an unwritable parent without creating the settings or a lock.
    #[test]
    fn preflight_refuses_unwritable_settings_parent() {
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("missing/hand-writer-reaper.env");
        let probe = FixtureProbe {
            mounts: vec![],
            writable: false,
        };
        assert_eq!(
            check_write_target(&target, &probe),
            Err("settings-directory-not-writable")
        );
        assert!(std::fs::read_dir(home.path()).unwrap().next().is_none());
    }
}
