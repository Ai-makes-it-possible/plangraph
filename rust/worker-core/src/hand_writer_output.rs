//! Atomic, recoverable removal of rebuildable output inside standalone hand-writer clones.
use crate::{
    cleanup_policy::in_time, disk_hygiene::file_identity as identity, lockfile,
    private_targets::open_at, run::record_io,
};
use std::{
    ffi::CString,
    fs::{self, File, Metadata},
    io::{self, Read as _},
    os::{
        fd::AsRawFd as _,
        unix::{
            ffi::OsStrExt as _,
            fs::{MetadataExt as _, PermissionsExt as _},
        },
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

type Identity = (u64, u64);
const STATE: &str = "plangraph-output-reclaim";
const CARGO_STATE: &str = "plangraph-cargo-output-reclaim";
const PARKED: &str = "output";
const RECORD: &str = "receipt.json";
const LOCK: &str = "lock";
const CONFINED: u64 = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_XDEV;

#[derive(serde::Deserialize, serde::Serialize)]
struct Record {
    original: PathBuf,
    identity: Identity,
    // An older receipt cannot say whether any files were already removed.
    #[serde(default)]
    deleting: Option<bool>,
}

/// Locate a parked output for callers that need to keep the whole checkout.
pub(crate) fn pending(clone: &Path) -> io::Result<Option<(PathBuf, PathBuf)>> {
    Ok(pending_outputs(clone)?.into_iter().next())
}

/// Locate parked Cargo and npm output, including receipts written before the slots were split.
pub(crate) fn pending_outputs(clone: &Path) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    Ok([pending_at(clone, STATE)?, pending_at(clone, CARGO_STATE)?]
        .into_iter()
        .flatten()
        .collect())
}

/// Read one checkout-local parking receipt and verify the held directory's identity.
fn pending_at(clone: &Path, slot: &str) -> io::Result<Option<(PathBuf, PathBuf)>> {
    let parked = clone.join(".git").join(slot).join(PARKED);
    if parked
        .symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        return Ok(None);
    }
    let git = directory_at(&open_owned_directory(clone)?, Path::new(".git"))?;
    let state = directory_at(&git, Path::new(slot))?;
    let record = load(&state)?;
    checked_directory(&state, Path::new(PARKED), record.identity)?;
    Ok(Some((clone.join(record.original), parked)))
}

/// Parking receipts and locks do not change the checkout's activity clock.
pub(crate) fn is_state_path(clone: &Path, path: &Path) -> bool {
    [STATE, CARGO_STATE]
        .iter()
        .any(|slot| path == clone.join(".git").join(slot))
}

/// Validate the restore destination recorded before the atomic rename.
fn relative_output<'a>(clone: &Path, output: &'a Path) -> io::Result<&'a Path> {
    let relative = output.strip_prefix(clone).map_err(io::Error::other)?;
    if relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
        && !relative.starts_with(".git")
        && (super::automatic_reap::CARGO_TARGETS
            .iter()
            .any(|name| relative == Path::new(name))
            || relative.ends_with("node_modules"))
    {
        return Ok(relative);
    }
    Err(io::Error::other("invalid hand-writer output name"))
}

/// Read a bounded receipt through the held Git directory.
fn load(git: &File) -> io::Result<Record> {
    let file = open_at(
        git.as_raw_fd(),
        Path::new(RECORD),
        libc::O_RDONLY | libc::O_NONBLOCK,
        CONFINED,
    )?;
    let meta = file.metadata()?;
    if !meta.is_file() || !owned(&meta) || meta.len() > 32 * 1024 {
        return Err(io::Error::other("invalid hand-writer output receipt"));
    }
    let mut data = Vec::new();
    file.take(32 * 1024 + 1).read_to_end(&mut data)?;
    let record: Record = serde_json::from_slice(&data)?;
    relative_output(Path::new(""), &record.original)?;
    Ok(record)
}

/// Persist the receipt before moving or mutating output.
fn save(state: &File, record: &Record, end: Option<Instant>) -> io::Result<()> {
    record_io::atomic_write_private_checked(
        &descriptor_path(state).join(RECORD),
        &serde_json::to_vec(record)?,
        &|| in_time(end),
    )?;
    state.sync_all()
}

/// Rename under two held directory descriptors without replacing anything at the destination.
pub(crate) fn rename(from: &File, source: &Path, to: &File, destination: &Path) -> io::Result<()> {
    let source = CString::new(source.as_os_str().as_bytes())?;
    let destination = CString::new(destination.as_os_str().as_bytes())?;
    // SAFETY: descriptors and both terminated names remain valid across the call.
    if unsafe {
        libc::renameat2(
            from.as_raw_fd(),
            source.as_ptr(),
            to.as_raw_fd(),
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } == 0
    {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Reclaim parked output after rechecking process evidence and protection at its original path.
pub(crate) fn reclaim(
    clone: &Path,
    original: &Path,
    id: Identity,
    recovery: bool,
    end: Option<Instant>,
    before_rename: impl FnOnce() -> io::Result<()>,
    check_processes: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    before_rename()?;
    in_time(end)?;
    crate::automatic_reap::reject_protected(original)?;
    let relative = relative_output(clone, original)?;
    let parent_name = relative
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let leaf = Path::new(relative.file_name().unwrap());
    let checkout = open_owned_directory(clone)?;
    let git = directory_at(&checkout, Path::new(".git"))?;
    let slot = if original.ends_with("node_modules")
        || (recovery && pending_at(clone, STATE)?.is_some_and(|(path, _)| path == original))
    {
        STATE
    } else {
        CARGO_STATE
    };
    if !recovery {
        record_io::ensure_private_dir(&descriptor_path(&git).join(slot))?;
    }
    let state = directory_at(&git, Path::new(slot))?;
    if state.metadata()?.mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "hand-writer recovery state is not private",
        ));
    }
    let state_path = clone.join(".git").join(slot);
    let state_fd_path = descriptor_path(&state);
    let lock = lockfile::lock_private(&state_fd_path.join(LOCK), Duration::ZERO)
        .map_err(io::Error::other)?;
    let parent = directory_at(&checkout, parent_name)?;
    require_location(&parent, original.parent().unwrap())?;
    require_location(&state, &state_path)?;
    let parked = Path::new(PARKED);
    let (output, mut record) = if recovery {
        let record = load(&state)?;
        if record.original != relative || record.identity != id {
            return Err(io::Error::other("parked output receipt changed"));
        }
        (checked_directory(&state, parked, id)?, record)
    } else {
        match state_fd_path.join(parked).symlink_metadata() {
            Ok(_) => return Err(io::Error::other("previous hand-writer output still parked")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        let record = Record {
            original: relative.to_owned(),
            identity: id,
            deleting: Some(false),
        };
        save(&state, &record, end)?;
        let output = checked_directory(&parent, leaf, id)?;
        require_location(&parent, original.parent().unwrap())?;
        require_location(&state, &state_path)?;
        in_time(end)?;
        rename(&parent, leaf, &state, parked)?;
        (output, record)
    };

    let parked_path = state_path.join(parked);
    let eligible = (|| {
        require_location(&output, &parked_path)?;
        crate::disk_runtime::with_cleanup_fds(
            [&checkout, &git, &state, &parent, &output, lock.file()],
            || check_processes(&parked_path),
        )?;
        require_location(&parent, original.parent().unwrap())?;
        // The descriptor alias with a trailing dot walks the held directory, never its old name.
        crate::cleanup_policy::Policy::load()?.check_relocated(
            original,
            &descriptor_path(&output).join("."),
            Some(clone),
            end,
        )?;
        in_time(end)
    })();
    if let Err(reason) = eligible {
        if record.deleting != Some(false) {
            return Err(io::Error::other(format!(
                "{reason}; parked output retained: {}",
                parked_path.display()
            )));
        }
        checked_directory(&state, parked, id)?;
        require_location(&state, &state_path)?;
        if let Err(error) = require_location(&parent, original.parent().unwrap())
            .and_then(|()| rename(&state, parked, &parent, leaf))
        {
            let cause = if error.kind() == io::ErrorKind::AlreadyExists {
                "original name occupied"
            } else {
                "original name unavailable"
            };
            return Err(io::Error::other(format!(
                "{reason}; parked output retained ({cause}): {}",
                parked_path.display()
            )));
        }
        return Err(reason);
    }
    // All content access is relative to the held directory. The final unlink removes only the
    // empty directory at the still-verified parked name.
    require_location(&output, &parked_path)?;
    crate::cargo_pool_trim::mount_guard(clone, &parked_path)?;
    if record.deleting != Some(true) {
        record.deleting = Some(true);
        save(&state, &record, end)?;
    }
    remove_contents(&output, end)?;
    checked_directory(&state, parked, id)?;
    unlink(&state, parked, libc::AT_REMOVEDIR)?;
    match fs::remove_file(state_fd_path.join(RECORD)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Open the absolute directory without following any component as a symbolic link.
pub(crate) fn open_owned_directory(clone: &Path) -> io::Result<File> {
    let file = open_at(
        libc::AT_FDCWD,
        clone,
        libc::O_RDONLY | libc::O_DIRECTORY,
        libc::RESOLVE_NO_SYMLINKS,
    )?;
    if !owned(&file.metadata()?) {
        return Err(io::Error::other("output parent owner changed"));
    }
    Ok(file)
}

/// Open a directory confined to the held parent and on the same mount.
pub(crate) fn directory_at(parent: &File, name: &Path) -> io::Result<File> {
    let file = open_at(
        parent.as_raw_fd(),
        name,
        libc::O_RDONLY | libc::O_DIRECTORY,
        CONFINED,
    )?;
    if !owned(&file.metadata()?) {
        return Err(io::Error::other("hand-writer directory owner changed"));
    }
    Ok(file)
}

/// Reopen a leaf by descriptor and verify the device and inode proven before removal.
pub(crate) fn checked_directory(parent: &File, name: &Path, id: Identity) -> io::Result<File> {
    let dir = directory_at(parent, name)?;
    if identity(&dir.metadata()?) != id {
        return Err(io::Error::other("hand-writer output identity changed"));
    }
    Ok(dir)
}

/// A kernel-generated alias for a directory we already hold.
pub(crate) fn descriptor_path(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

/// Refuse a directory that moved after its descriptor was opened.
pub(crate) fn require_location(file: &File, path: &Path) -> io::Result<()> {
    if fs::read_link(descriptor_path(file))? != path {
        return Err(io::Error::other("hand-writer directory moved"));
    }
    Ok(())
}

/// Whether a directory or leaf belongs to the cleanup account.
fn owned(meta: &Metadata) -> bool {
    // SAFETY: geteuid has no preconditions.
    meta.uid() == unsafe { libc::geteuid() }
}

/// Remove entries through their held parent without following links or crossing mounts.
pub(crate) fn remove_contents(dir: &File, end: Option<Instant>) -> io::Result<()> {
    remove_contents_until(dir, &|| in_time(end), &mut |_| {})
}

/// Report successful unlinks as they happen, crediting only the final link of each file.
pub(crate) fn remove_contents_until(
    dir: &File,
    check_time: &impl Fn() -> io::Result<()>,
    progress: &mut impl FnMut(u64),
) -> io::Result<()> {
    check_time()?;
    let meta = dir.metadata()?;
    if meta.mode() & 0o700 != 0o700 {
        dir.set_permissions(fs::Permissions::from_mode(meta.mode() | 0o700))?;
    }
    for entry in fs::read_dir(descriptor_path(dir))? {
        check_time()?;
        let name = entry?.file_name();
        let name = Path::new(&name);
        crate::automatic_reap::reject_protected(name)?;
        let node = open_at(
            dir.as_raw_fd(),
            name,
            libc::O_PATH | libc::O_NOFOLLOW,
            CONFINED,
        )?;
        let meta = node.metadata()?;
        if !owned(&meta) {
            return Err(io::Error::other(
                "hand-writer output contains another owner's file",
            ));
        }
        if meta.is_dir() {
            let child = checked_directory(dir, name, identity(&meta))?;
            remove_contents_until(&child, check_time, progress)?;
            check_time()?;
            checked_directory(dir, name, identity(&meta))?;
            unlink(dir, name, libc::AT_REMOVEDIR)?;
            progress(meta.blocks().saturating_mul(512));
        } else {
            unlink(dir, name, 0)?;
            progress(if meta.nlink() == 1 {
                meta.blocks().saturating_mul(512)
            } else {
                0
            });
        }
    }
    Ok(())
}

/// Unlink a single name relative to the held parent descriptor.
pub(crate) fn unlink(parent: &File, name: &Path, flags: i32) -> io::Result<()> {
    let name = CString::new(name.as_os_str().as_bytes())?;
    // SAFETY: the descriptor and terminated name remain valid across the call.
    if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
#[path = "hand_writer_output_tests.rs"]
mod tests;
