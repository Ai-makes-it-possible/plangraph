//! Verify the configured mount and create a private dump directory.
use super::Mode;
use crate::atomic;
use pg_worker_core::{
    host_profile::{home_form, HostProfile},
    hosts::HostEntry,
    run::record_io::create_private_dir,
    work_disks::mounted_space,
};
use std::{
    fs::{File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};
/// Read the dump destination from the self entry and the boundary from its local profile.
pub(super) fn directory_status(
    home: &Path,
    config: &Path,
    host: &HostEntry,
    setting: &str,
    mode: Mode,
) -> (i32, &'static str) {
    let Some(value) = host
        .env
        .get(setting)
        .filter(|value| !value.trim().is_empty())
    else {
        return (1, super::linux::missing_input(mode));
    };
    let result = dump_directory(
        home,
        config,
        host,
        Path::new(value.trim_end_matches('/')),
        mode,
    );
    match result {
        Ok("missing") => (1, "missing"),
        Ok(status) => (0, status),
        Err(reason) => (2, reason),
    }
}

/// Check the deepest configured mount and pin its existing parent before touching the target.
fn dump_directory(
    home: &Path,
    config: &Path,
    host: &HostEntry,
    target: &Path,
    mode: Mode,
) -> Result<&'static str, &'static str> {
    let parent = target
        .parent()
        .filter(|_| plain_absolute(target))
        .ok_or("unsafe-path")?;
    let profile =
        HostProfile::load(&config.join("host-profile.toml")).map_err(|_| "profile-unavailable")?;
    if profile.host != host.id {
        return Err("profile-mismatch");
    }
    let mount = profile
        .drives
        .iter()
        .map(|drive| {
            let path = home_form(&drive.path);
            path.strip_prefix("$HOME/")
                .map_or_else(|| PathBuf::from(&path), |tail| home.join(tail))
        })
        .filter(|path| target.starts_with(path))
        .max_by_key(|path| path.components().count())
        .ok_or("mount-unavailable")?;
    if !parent.starts_with(&mount) {
        return Err("unsafe-path");
    }
    let boundary = open_directory(&mount).map_err(|_| "mount-unavailable")?;
    let mount_meta = boundary.metadata().map_err(|_| "mount-unavailable")?;
    mounted_space(&mount).map_err(|_| "mount-unavailable")?;

    let pinned = open_directory(parent).map_err(|_| "unsafe-parent")?;
    let mounted_parent = PathBuf::from("/proc/self/fd").join(pinned.as_raw_fd().to_string());
    if mounted_parent.read_link().ok().as_deref() != Some(parent)
        || pinned.metadata().map_err(|_| "unsafe-parent")?.dev() != mount_meta.dev()
        || !mount
            .metadata()
            .is_ok_and(|meta| meta.dev() == mount_meta.dev() && meta.ino() == mount_meta.ino())
    {
        return Err("unsafe-parent");
    }
    // Holding the parent descriptor keeps mutations on the verified filesystem.
    let path = mounted_parent.join(target.file_name().ok_or("unsafe-path")?);
    configure_directory(&path, mount_meta.dev(), mode)
}

/// Reject relative paths, traversal segments and characters outside the dump path grammar.
fn plain_absolute(path: &Path) -> bool {
    path.to_str()
        .and_then(|path| path.strip_prefix('/'))
        .is_some_and(|tail| {
            tail.split('/').all(|part| {
                !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_+.-".contains(&b))
            })
        })
}

/// Hold a directory descriptor without following a link at the opened boundary.
fn open_directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

/// Create only a missing leaf, checking again after taking the per-target lock.
fn configure_directory(path: &Path, device: u64, mode: Mode) -> Result<&'static str, &'static str> {
    if private_directory(path, device)? {
        return Ok("ok");
    }
    match mode {
        Mode::Check => return Ok("missing"),
        Mode::DryRun => return Ok("would-create"),
        Mode::Apply => {}
    }
    let _lock = atomic::lock(path).map_err(|_| "lock-unavailable")?;
    if private_directory(path, device)? {
        return Ok("ok");
    }
    create_private_dir(path).map_err(|_| "create-failed")?;
    if !private_directory(path, device)? {
        return Err("incomplete");
    }
    Ok("created")
}

/// Accept a real directory on the selected filesystem with owner-only access.
fn private_directory(path: &Path, device: u64) -> Result<bool, &'static str> {
    match path.symlink_metadata() {
        Ok(meta) => {
            // SAFETY: geteuid is a read-only identity query.
            let owner = unsafe { libc::geteuid() };
            if meta.is_dir()
                && meta.dev() == device
                && meta.uid() == owner
                && meta.mode() & 0o777 == 0o700
            {
                Ok(true)
            } else {
                Err("unsafe-directory")
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("directory-unavailable"),
    }
}
