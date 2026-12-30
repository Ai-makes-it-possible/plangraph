//! Work-place checks using the Cargo, cleanup and worktree placement readers.
use super::{BUILD, CLEANER};
use pg_worker_core::{
    automatic_reap::{overlaps_hand_writer_root, validate_hand_writer_root},
    cargo_build_target::{self, MountProbe},
    cargo_cache::{shared_target_from, under_roots},
    cargo_pool,
    host_profile::WORKTREE_POLICY,
    work_disks::{self, WORKTREE_MOUNTS, WORKTREE_SELECTION},
    writer_start,
};
use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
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
    check_output(&placement.primary, blocked)?;
    Ok(placement.primary)
}

/// Check both of the output roots used by Cargo placement.
fn check_output(primary: &Path, blocked: &[PathBuf]) -> Result<(), &'static str> {
    let pool = cargo_pool::pool_root(primary).map_err(|_| "build-placement-unavailable")?;
    let probe = writer_start::system_probe();
    let mounts = probe
        .mount_points()
        .map_err(|_| "build-mounts-unavailable")?;
    for path in [primary, pool.as_path()] {
        check_boundary(path, blocked, true)?;
        if mounts
            .iter()
            .any(|mount| mount != path && under_roots(mount, &[path]))
        {
            return Err("nested-cargo-mount");
        }
    }
    Ok(())
}

/// Preview the same configured build mounts as writer admission without taking a drive turn.
pub(super) fn check_build(
    home: &Path,
    host: &str,
    cli: &BTreeMap<String, String>,
    wanted: &BTreeMap<&str, String>,
    defaults: &BTreeMap<&str, String>,
    blocked: &[PathBuf],
) -> Result<(), &'static str> {
    let site_build = Path::new(&wanted[BUILD]);
    let site_writers = Path::new(&wanted[CLEANER]);
    check_output(site_build, blocked)?;
    if under_roots(site_build, &[site_writers]) {
        return Err("cargo-inside-writer-root");
    }

    let lookup = |key: &str| {
        env::var_os(key)
            .or_else(|| cli.get(key).map(OsString::from))
            .or_else(|| defaults.get(key).map(OsString::from))
    };
    // Only the build half is relevant here. Managed worktree boundaries are checked separately.
    let build_lookup = |key: &str| match key {
        "HOME" => Some(home.as_os_str().to_owned()),
        WORKTREE_MOUNTS | WORKTREE_POLICY | WORKTREE_SELECTION => None,
        _ => lookup(key),
    };
    let mounted = writer_start::next_start(
        &build_lookup,
        &[],
        None,
        host,
        writer_start::Intent::Ask,
        work_disks::mounted_space,
        &writer_start::system_probe(),
    )
    .map_err(|_| "build-placement-unavailable")?
    .build;
    let effective = if let Some(placement) = mounted {
        check_output(&placement.primary, blocked)?;
        if !under_roots(&placement.primary, &[site_build])
            || !under_roots(site_build, &[&placement.primary])
        {
            return Err("effective-build-root-differs");
        }
        placement.primary
    } else {
        legacy_target(home, lookup(BUILD).as_deref(), blocked)?
    };
    let roots: Vec<_> = cleaner_roots(lookup(CLEANER).as_deref()).collect();
    if under_roots(
        &effective,
        &roots.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
    ) {
        return Err("cargo-inside-writer-root");
    }
    Ok(())
}
