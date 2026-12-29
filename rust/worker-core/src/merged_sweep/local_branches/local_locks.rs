//! Hold checkout and ref publication locks while proving a local branch deletion.
use crate::{lockfile, workspace_resolver::git_command};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read as _, Write as _},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    process::Stdio,
    time::Instant,
};

/// Don't queue behind a creator with an aging claims snapshot.
pub(super) fn try_native(common: &Path) -> io::Result<lockfile::LockGuard> {
    lockfile::try_lock(&crate::worktree::mutation_lock_path(common))
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("worktree mutation in progress"))
}

/// Take the legacy registration locks in the configured roots.
pub(super) fn legacy(options: &super::super::Options<'_>) -> io::Result<Vec<lockfile::LockGuard>> {
    let mut roots = BTreeSet::new();
    for root in options
        .roots
        .iter()
        .cloned()
        .chain([options.state.join("worktrees")])
    {
        match root.canonicalize() {
            Ok(root) => {
                roots.insert(root);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    roots
        .iter()
        .map(|root| crate::reaper::legacy_creation_lock(root))
        .collect()
}

/// Include the primary checkout and every linked Git admin directory.
fn git_dirs(common: &Path) -> io::Result<Vec<PathBuf>> {
    let mut dirs = vec![common.to_owned()];
    match fs::read_dir(common.join("worktrees")) {
        Ok(rows) => {
            for row in rows {
                let row = row?;
                if !row.file_type()?.is_dir() {
                    return Err(io::Error::other("unreadable worktree registration"));
                }
                dirs.push(row.path());
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(dirs)
}

/// Fail closed for an attached checkout or branch named by a detached operation.
pub(super) fn check(common: &Path, name: &str) -> io::Result<()> {
    let short = &name[super::HEADS.len()..];
    for dir in git_dirs(common)? {
        let head = dir.join("HEAD");
        if !head.symlink_metadata()?.is_file() {
            return Err(io::Error::other("unsafe worktree HEAD"));
        }
        let head = fs::read_to_string(head)?;
        match head.trim_end() {
            value if value.strip_prefix("ref: ") == Some(name) => {
                return Err(io::Error::other("checked out"));
            }
            value if value.starts_with("ref: refs/") || crate::lane_delete::valid_sha(value) => {}
            _ => return Err(io::Error::other("unreadable worktree HEAD")),
        }
        for op in [
            "rebase-apply/head-name",
            "rebase-merge/head-name",
            "BISECT_START",
        ] {
            match fs::read_to_string(dir.join(op)) {
                Ok(branch) if [name, short].contains(&branch.trim_end()) => {
                    return Err(io::Error::other("rebase or bisect in progress"));
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if let Some((parent, _)) = op.split_once('/') {
                        if dir.join(parent).try_exists()? {
                            return Err(io::Error::other("incomplete rebase metadata"));
                        }
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

pub(super) struct GitLock(PathBuf);

impl Drop for GitLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Hold the files Git itself locks for checkout and HEAD publication.
pub(super) fn checkout(common: &Path) -> io::Result<Vec<GitLock>> {
    let mut locks = Vec::new();
    for dir in git_dirs(common)? {
        for name in ["HEAD.lock", "index.lock"] {
            let path = dir.join(name);
            fs::File::options()
                .write(true)
                .create_new(true)
                .open(&path)?;
            locks.push(GitLock(path));
        }
    }
    Ok(locks)
}

/// Pin main and the exact branch ref before the last checkout and reflog checks.
pub(super) fn delete(
    repo: &Path,
    name: &str,
    tip: &str,
    main: &str,
    end: Instant,
    verify: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let (mut control, child) = UnixStream::pair()?;
    let budget = end.saturating_duration_since(Instant::now());
    if budget.is_zero() {
        return Err(io::Error::other("worktree lock budget expired"));
    }
    control.set_read_timeout(Some(budget))?;
    let mut cmd = git_command(repo);
    cmd.args([
        "--no-replace-objects",
        "update-ref",
        "--no-deref",
        "--stdin",
    ])
    .stdin(OwnedFd::from(child.try_clone()?))
    .stdout(OwnedFd::from(child))
    .stderr(Stdio::null());
    std::thread::scope(|scope| {
        let git = scope.spawn(move || crate::stall::status_until(&mut cmd, end));
        let decision = (|| {
            write!(
                control,
                "start\nverify {} {main}\ndelete {name} {tip}\nprepare\n",
                super::MAIN
            )?;
            let mut ready = [0; b"start: ok\nprepare: ok\n".len()];
            control.read_exact(&mut ready)?;
            if &ready != b"start: ok\nprepare: ok\n" {
                return Err(io::Error::other("unexpected Git ref transaction response"));
            }
            verify()?;
            if Instant::now() >= end {
                return Err(io::Error::other("worktree lock budget expired"));
            }
            control.write_all(b"commit\n")
        })();
        // Closing the input aborts a prepared transaction if verification refused it.
        control.shutdown(std::net::Shutdown::Write)?;
        let status = git
            .join()
            .map_err(|_| io::Error::other("Git ref transaction failed"))??;
        if !status.success() {
            return Err(io::Error::other(format!(
                "Git could not delete the exact ref ({status})"
            )));
        }
        decision
    })
}
