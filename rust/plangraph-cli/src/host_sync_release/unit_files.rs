//! Atomic publication and rollback of user unit definitions.

use std::{
    collections::BTreeMap,
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

/// Inspect a unit destination while accepting a checkout link as a replaceable entry.
pub(super) fn unit_destination(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() || metadata.is_symlink() => Ok(Some(metadata)),
        Ok(_) => Err(io::Error::other(
            "unit target must be a regular file or symlink",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Publish a unit without following its old symlink or taking permissions from its referent.
pub(super) fn write_unit(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let permissions = unit_destination(path)?
        .filter(fs::Metadata::is_file)
        .map(|metadata| metadata.permissions());
    crate::atomic::stage_replacement(path, |file| {
        file.write_all(bytes)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        Ok(())
    })
}

/// Restore the link entry that was present before publishing a unit.
#[cfg(unix)]
pub(super) fn restore_unit_link(path: &Path, link: &Path) -> io::Result<()> {
    unit_destination(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent"))?;
    let stage = tempfile::tempdir_in(parent)?;
    let staged = stage.path().join("unit");
    std::os::unix::fs::symlink(link, &staged)?;
    fs::rename(staged, path)?;
    fs::File::open(parent)?.sync_all()
}

/// Whether `to` is already a regular file with the bytes and mode of `from`.
pub(super) fn unchanged(from: &Path, to: &Path) -> bool {
    fs::symlink_metadata(to)
        .ok()
        .zip(fs::symlink_metadata(from).ok())
        .is_some_and(|(to_meta, from_meta)| {
            to_meta.is_file() && to_meta.permissions() == from_meta.permissions()
        })
        && fs::read(to).ok() == fs::read(from).ok()
}

/// Stage a replacement if the destination differs or is a symlink.
pub(super) fn queue_file(
    bytes: Vec<u8>,
    target: PathBuf,
    writes: &mut BTreeMap<PathBuf, Vec<u8>>,
) -> io::Result<()> {
    let at_target = |error| io::Error::other(format!("{}: {error}", target.display()));
    if unit_destination(&target)
        .map_err(at_target)?
        .is_some_and(|metadata| metadata.is_file())
        && fs::read(&target).map_err(at_target)? == bytes
    {
        return Ok(());
    }
    if writes.insert(target.clone(), bytes).is_some() {
        return Err(io::Error::other(format!(
            "duplicate unit destination {}",
            target.display()
        )));
    }
    Ok(())
}
