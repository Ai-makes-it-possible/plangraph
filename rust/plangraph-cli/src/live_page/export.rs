//! Stage the verified revision outside the served and mutable trees.

use super::{
    config::{export_location, overlaps, resolved},
    sha, Config, Effects, State,
};
use std::{
    fs, io,
    path::{Component, Path},
    process::Command,
};

/// Export the commit recorded by follow only when it still matches the live checkout.
pub(super) fn tree(cfg: &Config, git: &impl Effects) -> Result<String, Option<String>> {
    let parent = cfg.state.parent().ok_or(None)?;
    fs::create_dir_all(parent).map_err(|_| None)?;
    let _lock = crate::atomic::lock(&cfg.state).map_err(|_| None)?;
    let head = git
        .git(&["rev-parse", "HEAD"])
        .and_then(|text| sha(&text).map(str::to_owned));
    let good = State::load(&cfg.state).green_sha;
    let Some(commit) = head
        .as_deref()
        .filter(|commit| good.as_deref() == Some(*commit))
    else {
        return Err(head);
    };
    stage(cfg, git, commit).map_err(|_| head.clone())?;
    Ok(commit.to_owned())
}

/// Validate the Git tree, unpack its archive in a private directory, and replace the export.
fn stage(cfg: &Config, git: &impl Effects, commit: &str) -> io::Result<()> {
    let destination = cfg.export();
    let parent = destination.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let tree = resolved(&cfg.tree)?;
    let out = resolved(&cfg.out)?;
    let target = resolved(parent)?.join("render-tree");
    let physical = export_location(&target)?;
    if [&target, &physical]
        .into_iter()
        .any(|path| overlaps(path, &out) || overlaps(path, &tree))
    {
        return Err(io::Error::other("unsafe export destination"));
    }
    let listing = git
        .git(&["ls-tree", "-rz", "--full-tree", commit])
        .ok_or_else(|| io::Error::other("unable to inspect verified tree"))?;
    if !safe_entries(&listing) {
        return Err(io::Error::other("unsafe Git archive member"));
    }

    let scratch = tempfile::tempdir_in(parent)?;
    let archive = scratch.path().join("tree.tar");
    let path = archive.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    git.git(&["archive", "--format=tar", "-o", path, commit])
        .ok_or_else(|| io::Error::other("git archive failed"))?;
    let content = scratch.path().join("content");
    fs::create_dir(&content)?;
    let mut tar = Command::new("tar");
    tar.arg("--extract")
        .arg("--no-same-owner")
        .arg("--no-same-permissions")
        .arg("--file")
        .arg(&archive)
        .arg("--directory")
        .arg(&content)
        .env_remove("TAR_OPTIONS");
    super::output(&mut tar).ok_or_else(|| io::Error::other("invalid git archive"))?;

    let old = scratch.path().join("previous");
    let moved = match fs::rename(&destination, &old) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if let Err(error) = fs::rename(content, &destination) {
        if moved && fs::rename(&old, &destination).is_err() {
            // Keep the previous export available for recovery even if the directory disappeared.
            eprintln!(
                "live-page: export rollback failed, previous export kept at {}",
                scratch.keep().display()
            );
        }
        return Err(error);
    }
    Ok(())
}

/// Git's archive contains one regular member per blob and directories for its parents.
pub(super) fn safe_entries(listing: &str) -> bool {
    listing.split_terminator('\0').all(|entry| {
        entry.split_once('\t').is_some_and(|(header, name)| {
            (header.starts_with("100644 blob ") || header.starts_with("100755 blob "))
                && !name.is_empty()
                && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
                && Path::new(name)
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
        })
    })
}
