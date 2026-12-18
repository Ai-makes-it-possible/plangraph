//! Serialize and stage an isolated pilot repository and its sibling allowlist.

use super::{capture, clean_command, Settings};
use std::{
    ffi::OsString,
    fs::{self, File, TryLockError},
    io,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    time::Duration,
};

pub(super) const CARDS: &str = "pilot:PILOT-1\npilot:PILOT-2\n";
const FAILED: &str = "operation failed; details redacted";
const LINK_FAILED: &str = "publishing the allowlist requires hard links";

/// Resolve the existing prefix before creating anything at the destination.
fn resolved_destination(input: &Path) -> Result<PathBuf, &'static str> {
    if input.as_os_str().is_empty() || input.components().any(|part| part == Component::ParentDir) {
        return Err("directory path is invalid");
    }
    let absolute = std::path::absolute(input).map_err(|_| FAILED)?;
    for ancestor in absolute.ancestors() {
        match ancestor.symlink_metadata() {
            Ok(_) => {
                let prefix = ancestor.canonicalize().map_err(|_| FAILED)?;
                let tail = absolute.strip_prefix(ancestor).map_err(|_| FAILED)?;
                return Ok(if tail.as_os_str().is_empty() {
                    prefix
                } else {
                    prefix.join(tail)
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Err(FAILED),
        }
    }
    Err(FAILED)
}

/// Keep only the temporary directories created by this setup in the cleanup list.
#[derive(Default)]
struct Parents(Vec<PathBuf>);

impl Parents {
    /// Materialize missing ancestors in order and retain them for failure cleanup.
    fn create(&mut self, parent: &Path) -> io::Result<()> {
        if parent.is_dir() {
            return Ok(());
        }
        self.create(
            parent
                .parent()
                .ok_or_else(|| io::Error::other("invalid parent"))?,
        )?;
        match fs::create_dir(parent) {
            Ok(()) => self.0.push(parent.to_owned()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && parent.is_dir() => (),
            Err(error) => return Err(error),
        }
        Ok(())
    }
}

impl Drop for Parents {
    /// Remove only empty directories, deepest first.
    fn drop(&mut self) {
        for path in self.0.iter().rev() {
            let _ = fs::remove_dir(path);
        }
    }
}

/// Take an exclusive lock or report the active publisher immediately.
fn lock(path: &Path) -> Result<File, &'static str> {
    let dir = File::open(path).map_err(|_| FAILED)?;
    match dir.try_lock() {
        Ok(()) => Ok(dir),
        Err(TryLockError::WouldBlock) => Err("another setup is publishing in this directory"),
        Err(TryLockError::Error(_)) => Err(FAILED),
    }
}

/// Refuse nonempty directories and anything other than a directory at the destination.
fn check_repo(repo: &Path) -> Result<(), &'static str> {
    match repo.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {
            if fs::read_dir(repo).map_err(|_| FAILED)?.next().is_some() {
                return Err("directory must be absent or empty");
            }
        }
        Ok(_) => return Err("directory must be absent or empty"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(_) => return Err(FAILED),
    }
    Ok(())
}

/// Accept only the exact generated regular allowlist as a recoverable leftover.
fn stale_allowlist(path: &Path) -> Result<bool, &'static str> {
    match path.symlink_metadata() {
        Ok(meta)
            if meta.is_file()
                && meta.len() == CARDS.len() as u64
                && fs::read(path).is_ok_and(|bytes| bytes == CARDS.as_bytes()) =>
        {
            Ok(true)
        }
        Ok(_) => Err("allowlist already exists"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(FAILED),
    }
}

/// Build the repo and its check from an empty staged directory with an isolated Git HOME.
fn prepare(staged: &Path, home: &Path, settings: &Settings) -> io::Result<()> {
    let git = |args: &[&str]| {
        let mut cmd = clean_command("git", settings, home);
        let result = capture(
            cmd.env("GIT_CONFIG_NOSYSTEM", "1")
                .current_dir(staged)
                .args([
                    "-c",
                    "user.name=Pilot",
                    "-c",
                    "user.email=pilot@example.invalid",
                ])
                .args(args),
            Duration::from_secs(30),
        )?;
        if result.status.success() {
            Ok(())
        } else {
            Err(io::Error::other("git failed"))
        }
    };
    git(&["init", "-b", "main", "--template="])?;
    pg_worker_core::remote_steps::write_file(
        &pg_worker_core::remote_steps::WriteFile {
            path: "check.sh".into(),
            mode: 0o755,
        },
        Some(staged),
        b"#!/bin/sh\nexit 0\n",
    )
    .map_err(io::Error::other)?;
    git(&["add", "--", "check.sh"])?;
    git(&["commit", "-m", "Initialize isolated pilot"])
}

/// Run the pilot setup with the filesystem's atomic rename operation.
pub(super) fn setup_repo(
    input: &Path,
    settings: &Settings,
) -> Result<(PathBuf, PathBuf), &'static str> {
    publish(input, settings, |staged, repo| fs::rename(staged, repo))
}

/// Publish the allowlist under lock before exposing the staged repository.
fn publish(
    input: &Path,
    settings: &Settings,
    expose_repo: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<(PathBuf, PathBuf), &'static str> {
    let repo = resolved_destination(input)?;
    let parent = repo.parent().ok_or("directory must have a parent")?;
    if repo.ancestors().any(|dir| {
        dir.join("src/plangraph").is_dir() && dir.join("rust/worker-core/Cargo.toml").is_file()
    }) {
        return Err("directory is inside checkout");
    }
    let mut allow_name = OsString::from(repo.file_name().ok_or("directory must have a name")?);
    allow_name.push(".cards.allow");
    let allow = parent.join(allow_name);
    let ancestor = parent
        .ancestors()
        .find(|path| path.is_dir())
        .ok_or(FAILED)?;
    let mut created = Parents::default();
    let _ancestor_lock = lock(ancestor)?;
    created.create(parent).map_err(|_| FAILED)?;
    let _parent_lock = (ancestor != parent).then(|| lock(parent)).transpose()?;
    check_repo(&repo)?;
    let stale = stale_allowlist(&allow)?;

    let stage = tempfile::Builder::new()
        .prefix(".pilot-repo-")
        .tempdir_in(parent)
        .map_err(|_| FAILED)?;
    let staged_repo = stage.path().join("repo");
    let staged_allow = stage.path().join("allow");
    let home = stage.path().join("home");
    for dir in [&staged_repo, &home] {
        fs::create_dir(dir).map_err(|_| FAILED)?;
    }
    prepare(&staged_repo, &home, settings).map_err(|_| FAILED)?;
    fs::write(&staged_allow, CARDS).map_err(|_| FAILED)?;
    if stale {
        fs::remove_file(&allow).map_err(|_| FAILED)?;
    }
    fs::hard_link(&staged_allow, &allow).map_err(link_refusal)?;
    if expose_repo(&staged_repo, &repo).is_err() {
        if let (Ok(staged), Ok(published)) = (staged_allow.metadata(), allow.symlink_metadata()) {
            if (staged.dev(), staged.ino()) == (published.dev(), published.ino()) {
                let _ = fs::remove_file(&allow);
            }
        }
        return Err(FAILED);
    }
    Ok((repo, allow))
}

/// Report unsupported hard links separately from publication collisions and other errors.
fn link_refusal(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::Unsupported | io::ErrorKind::CrossesDevices => LINK_FAILED,
        io::ErrorKind::AlreadyExists => "allowlist already exists",
        _ => FAILED,
    }
}

#[cfg(test)]
#[path = "setup_tests.rs"]
mod tests;
