//! Bound and validate Git evidence that can survive a checkout's removal.
use super::super::{target_lease, CARGO_TARGETS};
use super::unavailable;
use crate::cargo_cache::{lease_lock_path, CacheLease};
use crate::main_target::{advertised_origin_tips, checkout_head, fetch_origin, git_status};
use std::{io, os::unix::ffi::OsStrExt, path::Path, time::Instant};

/// Recognize empty, regular Cargo lock anchors Git reports as ignored.
pub(super) fn ignored_lease(clone: &Path, ignored: &[u8]) -> io::Result<bool> {
    for relative in CARGO_TARGETS {
        let lease = lease_lock_path(Path::new(relative))?;
        if lease.as_os_str().as_bytes() == ignored {
            return Ok(clone
                .join(lease)
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() == 0));
        }
    }
    Ok(false)
}

/// Hold existing Cargo cache locks across removal of an enclosing checkout.
pub(super) fn checkout_leases<'a>(
    checkouts: impl Iterator<Item = &'a Path>,
) -> io::Result<Vec<CacheLease>> {
    let mut leases = Vec::new();
    for checkout in checkouts {
        for relative in CARGO_TARGETS {
            let target = checkout.join(relative);
            let anchor = lease_lock_path(&target)?;
            match anchor.canonicalize() {
                Ok(path) if path == anchor => leases.extend(target_lease(&target, false)?),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
                Ok(_) => return Err(io::Error::other("unsafe build cache lock")),
            }
        }
    }
    Ok(leases)
}

/// Require a valid full object ID for the checked-out commit.
pub(super) fn head(clone: &Path, branch: &str, end: Instant) -> io::Result<Vec<u8>> {
    checkout_head(clone, branch, end)
        .map_err(|error| unavailable("checkout HEAD unavailable", error))?
        .ok_or_else(|| io::Error::other("unborn HEAD"))
}

/// Pin the fetch origin to which the pull and publication evidence applies.
pub(super) fn origin(clone: &Path, end: Instant) -> io::Result<Vec<u8>> {
    fetch_origin(clone, end)
        .map_err(|error| unavailable("PR origin unavailable", error))?
        .ok_or_else(|| io::Error::other("no origin remote"))
}

/// Exclude only currently advertised commits, so stale tracking refs cannot release a clone.
pub(super) fn published(clone: &Path, end: Instant) -> io::Result<()> {
    let tips = advertised_origin_tips(clone, end)
        .map_err(|error| unavailable("remote publication unavailable", error))?;
    let Some(tips) = tips else {
        return Err(io::Error::other("no advertised origin refs"));
    };
    let args = [
        "--no-replace-objects",
        "rev-list",
        "--ignore-missing",
        "--max-count=1",
        "--all",
        "--reflog",
        "HEAD",
        "--stdin",
    ];
    let proof = git_status(clone, &args, end, Some(tips))
        .map_err(|error| unavailable("publication proof unavailable", error))?;
    if !proof.status.success() {
        return Err(unavailable(
            "publication proof unavailable",
            io::Error::other(format!("git rev-list: {}", proof.status)),
        ));
    }
    if !proof.stdout.is_empty() {
        return Err(io::Error::other("unpushed commits"));
    }
    Ok(())
}
