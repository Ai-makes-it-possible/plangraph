//! Use writer admission for Cargo invoked from a hand-writer shell.
use super::{free_share, resolve_writer_with, Placement, FREE_PERCENT};
use crate::{automatic_reap::ROOTS_ENV, cargo_cache, disk_runtime, work_disks};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

/// Take the host's writer placement when the current directory is in a configured writer clone.
pub(crate) fn hand_writer_target(
    home: &Path,
    effective: &BTreeMap<String, String>,
) -> io::Result<Option<Placement>> {
    let config = env::var_os("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map_or_else(|| home.join(".config"), PathBuf::from);
    let file = config.join("plangraph/hand-writer-reaper.env");
    let settings = match fs::read_to_string(&file) {
        Ok(text) => crate::remote_steps::parse_env_file(&text).map_err(io::Error::other)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            return Err(io::Error::other(format!(
                "hand-writer settings unavailable: {error}"
            )))
        }
    };
    let lookup = |key: &str| {
        env::var_os(key)
            .or_else(|| {
                settings
                    .iter()
                    .rev()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| OsString::from(value))
            })
            .or_else(|| effective.get(key).map(OsString::from))
    };
    let Some(roots) = work_disks::configured_list(lookup(ROOTS_ENV).as_deref()) else {
        return Ok(None);
    };
    let cwd = env::current_dir()?;
    let roots: Vec<_> = roots
        .iter()
        .filter(|root| root.is_absolute() && root.parent().is_some())
        .map(PathBuf::as_path)
        .collect();
    if !cargo_cache::under_roots(&cwd, &roots) {
        return Ok(None);
    }
    let build = resolve_writer_with(&lookup, || {
        let target = cargo_cache::shared_target_from(
            lookup("PLANGRAPH_CARGO_TARGET_DIR").as_deref(),
            home,
            &cwd,
        )?;
        check_legacy_space(&target, lookup(FREE_PERCENT).as_deref())?;
        Ok(target)
    })?;
    if cargo_cache::under_roots(&build.primary, &roots) {
        return Err(io::Error::other(
            "disk_low: shared Cargo target lies in a hand-writer root",
        ));
    }
    Ok(Some(build))
}

/// Apply the same unprofiled writer floor to the filesystem of a legacy shared target.
fn check_legacy_space(target: &Path, percent: Option<&std::ffi::OsStr>) -> io::Result<()> {
    let path = crate::workspace_launch::resolved(target).map_err(|error| {
        io::Error::other(format!(
            "disk_low: shared Cargo target unavailable: {error}"
        ))
    })?;
    let mut existing = path.as_path();
    loop {
        match existing.metadata() {
            Ok(meta) if meta.is_dir() => break,
            Ok(_) => {
                return Err(io::Error::other(
                    "disk_low: shared Cargo target is not a directory",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                existing = existing.parent().ok_or(error)?;
            }
            Err(error) => {
                return Err(io::Error::other(format!(
                    "disk_low: shared Cargo target unavailable: {error}"
                )))
            }
        }
    }
    let space = disk_runtime::disk_space(existing).map_err(|error| {
        io::Error::other(format!(
            "disk_low: cannot read shared Cargo drive {}: {error}",
            existing.display()
        ))
    })?;
    let share = free_share(percent, false, true)?;
    if !share.admits(space, work_disks::MIN_FREE_BYTES) {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!(
                "disk_low: shared Cargo drive {}: {}",
                existing.display(),
                share.shortage(space, work_disks::MIN_FREE_BYTES)
            ),
        ));
    }
    Ok(())
}
