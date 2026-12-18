//! Admission checks for operator-relocated Cargo directories.
use crate::cargo_build_target::MountProbe;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Resolve a Cargo directory once, validating a relocation against the host mount inventory.
pub(crate) fn directory(
    path: &Path,
    mounts: &[PathBuf],
    probe: &impl MountProbe,
    writable: bool,
) -> io::Result<PathBuf> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => Ok(path.to_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(path.to_owned()),
        Ok(metadata) if metadata.is_symlink() => {
            relocation(path, mounts, probe, writable).map_err(|error| {
                io::Error::other(format!("Cargo symlink {}: {error}", path.display()))
            })
        }
        Ok(_) => Err(io::Error::other("Cargo path is not a directory")),
        Err(error) => Err(error),
    }
}

/// Return the destination of an owned, writable directory on a separate mounted filesystem.
fn relocation(
    path: &Path,
    mounts: &[PathBuf],
    probe: &impl MountProbe,
    writable: bool,
) -> io::Result<PathBuf> {
    let target = path.canonicalize().map_err(|error| {
        if error.raw_os_error() == Some(libc::ELOOP) {
            io::Error::other("symlink loop")
        } else {
            io::Error::other(format!("destination unavailable: {error}"))
        }
    })?;
    if crate::cleanup_policy::enclosing_repo(&target)?.is_some() {
        return Err(io::Error::other("destination overlaps a checkout"));
    }
    let meta = target.symlink_metadata()?;
    if !meta.is_dir() {
        return Err(io::Error::other("destination is not a directory"));
    }
    check_owner(&meta)?;
    let mount = mounts
        .iter()
        .filter(|mount| target.starts_with(mount))
        .max_by_key(|mount| mount.components().count())
        .filter(|mount| mount.as_path() != target)
        .ok_or_else(|| io::Error::other("destination is not on a separate filesystem"))?;
    let device = probe.identity(mount)?.0;
    if mount
        .parent()
        .is_none_or(|parent| probe.identity(parent).map_or(true, |id| id.0 == device))
        || probe.identity(&target)?.0 != device
    {
        return Err(io::Error::other(
            "destination is not on a separate filesystem",
        ));
    }
    if writable && !probe.writable(&target, true) {
        return Err(io::Error::other("destination is not writable"));
    }
    Ok(target)
}

/// Restrict writable relocations to the account leasing the target.
#[cfg(unix)]
fn check_owner(meta: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid takes no arguments.
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other("destination has a different owner"));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_owner(_: &fs::Metadata) -> io::Result<()> {
    Err(io::Error::other("Cargo symlink owner check unavailable"))
}

/// Resolve a native writer's primary, pool and run directories through the same admission policy.
pub fn native_directory(path: &Path) -> io::Result<PathBuf> {
    let probe = crate::host_readiness::BuildMountProbe;
    // A normal path needs no mount inventory.
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_symlink()) {
        let path = std::path::absolute(directory(path, &[], &probe, true)?)?;
        return crate::workspace_launch::resolved(&path).map_err(io::Error::other);
    }
    directory(path, &probe.mount_points()?, &probe, true)
}
