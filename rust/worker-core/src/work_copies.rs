//! Shared inventory of host-owned Git checkouts.

use crate::{
    git,
    work_disks::{self, CheckoutKind},
    workspace_launch::git_worktree_path,
};
use serde::{Deserialize, Serialize};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

mod disposable;
pub use disposable::Disposable;
mod linked;
pub use linked::{attach, detach};
mod reap;
pub use reap::{project_usage, reap_disposable, run_checkouts};
mod store;
pub use store::Registry;
#[cfg(windows)]
mod windows_acl;
#[cfg(windows)]
pub use windows_acl::restore_managed_cache_acl;
#[cfg(test)]
#[path = "work_copies_tests.rs"]
mod tests;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyState {
    Live,
    Ended,
    Merged,
    Orphan,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkCopy {
    pub host: String,
    pub project: String,
    pub path: PathBuf,
    pub repository: Option<PathBuf>,
    pub kind: CheckoutKind,
    pub run_id: Option<String>,
    pub item_keys: Vec<String>,
    pub head: Option<String>,
    #[serde(default)]
    pub creation_head: Option<String>,
    pub state: CopyState,
    pub size_bytes: u64,
    pub last_use: i64,
    pub present: bool,
}

/// Metadata supplied by a checkout owner.
pub struct Owner<'a> {
    pub kind: CheckoutKind,
    pub run_id: Option<&'a str>,
    pub item_keys: &'a [String],
}

/// Use the same time representation for observations from every host.
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Resolve a new checkout path against its real parent before using it as a registry key.
fn checkout_path(path: &Path) -> io::Result<PathBuf> {
    let leaf = path
        .file_name()
        .ok_or_else(|| io::Error::other("checkout leaf required"))?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("checkout parent required"))?;
    Ok(git_worktree_path(&parent.canonicalize()?.join(leaf)))
}

/// Read the current checkout commit without using a caller-supplied head.
fn head(path: &Path) -> io::Result<String> {
    git::git(path, &["rev-parse", "--verify", "HEAD^{commit}"]).map_err(io::Error::other)
}

/// Identify the project by the source origin, with a local repository name fallback.
pub fn project(repo: &Path) -> io::Result<String> {
    let origin = git::git(repo, &["remote", "get-url", "origin"]).ok();
    origin
        .as_deref()
        .and_then(crate::host_profile::HostProfile::repo_of_origin)
        .or_else(|| repo.file_name().and_then(std::ffi::OsStr::to_str))
        .map(str::to_ascii_lowercase)
        .filter(|id| crate::hosts::valid_repo_id(id) && !id.ends_with('.'))
        .ok_or_else(|| io::Error::other("repository has no valid project id"))
}

/// Use the configured fleet identity consistently across producers on one host.
pub fn local_host() -> io::Result<String> {
    env::var("PLANGRAPH_WORK_COPY_HOST")
        .or_else(|_| env::var("HOST_LINK_ID"))
        .ok()
        .filter(|host| crate::fleet_series::valid_host(host))
        .ok_or_else(|| io::Error::other("work-copy registry requires a valid host id"))
}

/// Create a checkout using the producer's Git options and record the resulting identity.
pub fn create<T>(
    repo: &Path,
    path: &Path,
    owner: Owner<'_>,
    operation: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    let Some(mut registry) = Registry::configured()? else {
        return operation();
    };
    let path = checkout_path(path)?;
    let repository = git_worktree_path(&repo.canonicalize()?);
    let row = WorkCopy {
        host: local_host()?,
        project: project(&repository)?,
        path,
        repository: Some(repository),
        kind: owner.kind,
        run_id: owner.run_id.map(str::to_owned),
        item_keys: owner.item_keys.to_vec(),
        head: None,
        creation_head: None,
        state: CopyState::Live,
        size_bytes: 0,
        last_use: now(),
        present: true,
    };
    registry.created(row, operation)
}

/// Refresh the registered checkout's commit and lifecycle state after the owner uses it.
pub fn observe(path: &Path, state: CopyState) -> io::Result<()> {
    let Some(mut registry) = Registry::configured()? else {
        return Ok(());
    };
    registry.observe(&local_host()?, &checkout_path(path)?, state)
}

/// Resolve the existing native run on this host and refuse identity changes across resumes.
pub fn existing_run(id: &str, path: &Path) -> io::Result<Option<WorkCopy>> {
    let Some(mut registry) = Registry::configured()? else {
        return Ok(None);
    };
    let rows = registry.run_copies(id)?;
    if rows.is_empty() {
        return Ok(None);
    }
    let host = local_host()?;
    let path = checkout_path(path)?;
    rows.into_iter()
        .find(|row| row.host == host && row.path == path)
        .map(Some)
        .ok_or_else(|| {
            io::Error::other("run checkout belongs to a different registered host or path")
        })
}

/// Run the authorized removal and retain the row as an absent checkout after success.
pub fn remove<T>(path: &Path, operation: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let Some(mut registry) = Registry::configured()? else {
        return operation();
    };
    remove_registered(&mut registry, &local_host()?, path, operation)
}

/// Record that a run's checkout has ended before it is removed: a process stopped after the
/// delete then leaves a row the next pass records as absent.
#[cfg(target_os = "linux")]
pub(crate) fn ending(registry: &mut Registry, host: &str, path: &Path) -> io::Result<()> {
    registry.observe(host, &checkout_path(path)?, CopyState::Ended)
}

/// Remove with the same registry connection used to select a candidate.
pub(crate) fn remove_registered<T>(
    registry: &mut Registry,
    host: &str,
    path: &Path,
    operation: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    registry.removed(host, &checkout_path(path)?, operation)
}

/// Inspect the managed layout without following symlinks into other trees.
pub fn discover(root: &Path, host: &str) -> io::Result<Vec<WorkCopy>> {
    let root = git_worktree_path(&root.canonicalize()?);
    let mut copies = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let project = entry.file_name();
        let Some(project) = project
            .to_str()
            .filter(|id| crate::hosts::valid_repo_id(id))
        else {
            continue;
        };
        if !entry.file_type()?.is_dir() {
            continue;
        }
        for kind in CheckoutKind::ALL {
            let dir = work_disks::project_root(&root, project, kind)?;
            match dir.symlink_metadata() {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => continue,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            }
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();
                if !entry.file_type()?.is_dir() {
                    continue;
                }
                match path.join(".git").symlink_metadata() {
                    Ok(meta) if meta.is_dir() || meta.is_file() => {}
                    Ok(_) => continue,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                }
                copies.push(WorkCopy {
                    host: host.to_owned(),
                    project: project.to_owned(),
                    head: head(&path).ok(),
                    creation_head: None,
                    size_bytes: crate::disk_hygiene::scan(&path)?.0,
                    path,
                    repository: None,
                    kind,
                    run_id: None,
                    item_keys: Vec::new(),
                    state: CopyState::Orphan,
                    last_use: now(),
                    present: true,
                });
            }
        }
    }
    copies.sort_unstable_by(|left, right| left.path.cmp(&right.path));
    Ok(copies)
}
