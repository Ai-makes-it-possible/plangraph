//! Recoverable same-filesystem parking of configured Cargo output.
use crate::{
    cleanup_policy::{in_time, Policy},
    hand_writer_output::{
        checked_directory, descriptor_path, directory_at, open_owned_directory,
        remove_contents_until, rename, require_location, unlink,
    },
    private_targets::open_at,
    run::record_io,
};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    time::Instant,
};

pub(super) const PARK: &str = ".plangraph-pressure";
const OUTPUT: &str = "output";
const RECEIPT: &str = "receipt.json";
type Identity = (u64, u64);

#[derive(serde::Serialize, serde::Deserialize)]
struct Receipt {
    identity: Identity,
    deleting: bool,
}

/// The original name is preserved inside the private park directory of its parent.
fn location(original: &Path) -> io::Result<PathBuf> {
    let parent = original
        .parent()
        .ok_or_else(|| io::Error::other("target has no parent"))?;
    let name = original
        .file_name()
        .ok_or_else(|| io::Error::other("target has no name"))?;
    Ok(parent.join(PARK).join(name))
}

/// Only a parked output leaf requires recovery. An intent alone leaves the original intact.
pub(super) fn pending(original: &Path) -> io::Result<Option<PathBuf>> {
    let path = location(original)?.join(OUTPUT);
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => Ok(Some(path)),
        Ok(_) => Err(io::Error::other("parked output is not a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Hold the parent and both private parking directories on the original filesystem.
fn open_slot(parent: &File, original: &Path, create: bool) -> io::Result<File> {
    let name = Path::new(original.file_name().unwrap());
    let park = Path::new(PARK);
    let open_private = |parent: &File, component: &Path| {
        if create {
            match record_io::create_private_dir(&descriptor_path(parent).join(component)) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error),
            }
        }
        let dir = directory_at(parent, component)?;
        if dir.metadata()?.mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "pressure parking directory is not private",
            ));
        }
        Ok(dir)
    };
    open_private(&open_private(parent, park)?, name)
}

/// Read a bounded identity receipt through an already verified directory.
fn read_receipt(slot: &File) -> io::Result<Receipt> {
    let file = open_at(
        slot.as_raw_fd(),
        Path::new(RECEIPT),
        libc::O_RDONLY | libc::O_NONBLOCK,
        libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_XDEV,
    )?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != slot.metadata()?.uid() || meta.len() > 1024 {
        return Err(io::Error::other("invalid pressure parking receipt"));
    }
    let mut data = Vec::new();
    file.take(1025).read_to_end(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

/// Commit the parking intent before rename and the deletion intent before unlinking anything.
fn write_receipt(slot: &File, receipt: &Receipt, end: Instant) -> io::Result<()> {
    record_io::atomic_write_private_checked(
        &descriptor_path(slot).join(RECEIPT),
        &serde_json::to_vec(receipt)?,
        &|| in_time(Some(end)),
    )?;
    slot.sync_all()
}

/// Park and delete held output, preserving the deletion result if finishing the operation fails.
pub(super) fn remove(
    original: &Path,
    id: Identity,
    recovery: bool,
    linked: bool,
    end: Instant,
    progress: &mut Progress,
    check: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    remove_with(
        original,
        id,
        recovery,
        linked,
        end,
        progress,
        check,
        crate::disk_runtime::create_dir_at,
        || in_time(Some(end)),
    )
}

/// Track the output's parking state and successful unlinks.
#[derive(Default)]
pub(super) struct Progress {
    pub(super) credit: Option<u64>,
    pub(super) parked: bool,
    pub(super) complete: bool,
}

/// Record completed content and root deletion before attempting later steps that can fail.
#[allow(clippy::too_many_arguments)]
fn remove_with(
    original: &Path,
    id: Identity,
    recovery: bool,
    linked: bool,
    end: Instant,
    progress: &mut Progress,
    check: impl FnOnce(&Path) -> io::Result<()>,
    create_dir: impl FnOnce(&File, &std::ffi::OsStr) -> io::Result<File>,
    check_unlink_time: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let slot_path = location(original)?;
    let parent_path = original.parent().unwrap();
    let leaf = Path::new(original.file_name().unwrap());
    let parent = open_owned_directory(parent_path)?;
    let slot = open_slot(&parent, original, !recovery)?;
    require_location(&parent, parent_path)?;
    require_location(&slot, &slot_path)?;
    let parked = Path::new(OUTPUT);
    let path = slot_path.join(parked);
    crate::cargo_pool_trim::mount_guard(parent_path, if recovery { &path } else { original })?;
    let (file, mut receipt) = if recovery {
        let receipt = read_receipt(&slot)?;
        if receipt.identity != id {
            return Err(io::Error::other("pressure parking identity changed"));
        }
        (checked_directory(&slot, parked, id)?, receipt)
    } else {
        if pending(original)?.is_some() {
            return Err(io::Error::other("previous build output still parked"));
        }
        let file = checked_directory(&parent, leaf, id)?;
        let receipt = Receipt {
            identity: id,
            deleting: false,
        };
        write_receipt(&slot, &receipt, end)?;
        require_location(&parent, parent_path)?;
        require_location(&slot, &slot_path)?;
        in_time(Some(end))?;
        rename(&parent, leaf, &slot, parked)?;
        progress.parked = true;
        parent.sync_all()?;
        slot.sync_all()?;
        (file, receipt)
    };
    let eligible = (|| {
        require_location(&file, &path)?;
        crate::disk_runtime::with_cleanup_fds([&parent, &slot, &file], || check(&path))?;
        require_location(&parent, parent_path)?;
        Policy::load()?.check_relocated(
            original,
            &descriptor_path(&file).join("."),
            None,
            Some(end),
        )?;
        require_location(&file, &path)?;
        crate::cargo_pool_trim::mount_guard(parent_path, &path)?;
        in_time(Some(end))
    })();
    if let Err(reason) = eligible {
        if !receipt.deleting {
            checked_directory(&slot, parked, id)?;
            require_location(&slot, &slot_path)?;
            require_location(&parent, parent_path)?;
            if let Err(error) = rename(&slot, parked, &parent, leaf) {
                return Err(io::Error::other(format!(
                    "{reason}; parked output retained: {error}"
                )));
            }
            progress.parked = false;
        }
        return Err(reason);
    }
    if !receipt.deleting {
        receipt.deleting = true;
        write_receipt(&slot, &receipt, end)?;
    }
    let root_bytes = file.metadata()?.blocks().saturating_mul(512);
    let mut credit = |bytes| {
        progress.credit = Some(progress.credit.unwrap_or(0).saturating_add(bytes));
    };
    remove_contents_until(&file, &check_unlink_time, &mut credit)?;
    if linked {
        // Free space before creating the link destination. Keep the parked leaf and
        // receipt for a retry if directory allocation still fails.
        require_location(&parent, parent_path)?;
        in_time(Some(end))?;
        match create_dir(&parent, original.file_name().unwrap()) {
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
    }
    in_time(Some(end))?;
    checked_directory(&slot, parked, id)?;
    unlink(&slot, parked, libc::AT_REMOVEDIR)?;
    credit(root_bytes);
    progress.parked = false;
    progress.complete = true;
    fs::remove_file(descriptor_path(&slot).join(RECEIPT))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::symlink, time::Duration};

    /// A timeout after the first successful unlink reports that progress and leaves recovery intact.
    #[test]
    fn review_timed_out_parked_unlink_reports_progress() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let target = root.join("cargo-target");
        fs::create_dir(&target).unwrap();
        for name in ["first", "second"] {
            fs::write(target.join(name), [0x5a; 4096]).unwrap();
        }
        let expected = target.join("first").metadata().unwrap().blocks() * 512;
        let id = crate::disk_hygiene::file_identity(&target.metadata().unwrap());
        let path = location(&target).unwrap().join(OUTPUT);
        let mut progress = Progress::default();
        let error = remove_with(
            &target,
            id,
            false,
            false,
            Instant::now() + Duration::from_secs(30),
            &mut progress,
            |_| Ok(()),
            crate::disk_runtime::create_dir_at,
            || {
                if path.join("first").exists() && path.join("second").exists() {
                    Ok(())
                } else {
                    Err(io::ErrorKind::TimedOut.into())
                }
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(pending(&target).unwrap(), Some(path.clone()));
        assert_eq!(fs::read_dir(path).unwrap().count(), 1);
        assert_eq!(progress.credit, Some(expected));
        assert!(!progress.complete);
    }

    /// Recover a linked output when directory allocation needs space from the parked files.
    #[test]
    fn review_full_drive_frees_parked_files_before_recreating_link_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let target = root.join("cargo-target");
        let alias = root.join("pg-target-po");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("artifact"), [0x5a; 4096]).unwrap();
        symlink(&target, &alias).unwrap();
        let id = crate::disk_hygiene::file_identity(&target.metadata().unwrap());
        let end = || Instant::now() + Duration::from_secs(10);
        let slot = location(&target).unwrap();
        let artifact = slot.join(OUTPUT).join("artifact");
        let fail = |_: &File, _: &std::ffi::OsStr| Err(io::Error::from_raw_os_error(libc::ENOSPC));
        let mut progress = Progress::default();
        assert_eq!(
            remove_with(
                &target,
                id,
                false,
                true,
                end(),
                &mut progress,
                |_| Ok(()),
                fail,
                || Ok(())
            )
            .unwrap_err()
            .raw_os_error(),
            Some(libc::ENOSPC)
        );
        assert!(progress.credit.is_some_and(|bytes| bytes > 0));
        assert!(!progress.complete);
        assert!(!alias.exists());
        assert!(
            !artifact.exists(),
            "unlink must make room for directory allocation"
        );
        assert!(pending(&target).unwrap().is_some());
        let mut recovered = Progress::default();
        remove_with(
            &target,
            id,
            true,
            true,
            end(),
            &mut recovered,
            |_| Ok(()),
            |parent, name| {
                if artifact.exists() {
                    return Err(io::Error::from_raw_os_error(libc::ENOSPC));
                }
                crate::disk_runtime::create_dir_at(parent, name)
            },
            || Ok(()),
        )
        .unwrap();
        assert!(recovered.complete);
        assert!(alias.is_dir());
        assert!(pending(&target).unwrap().is_none());
        assert!(!slot.join(RECEIPT).exists());
    }
}
