//! Compare immutable Git trees and reconstruct a two-parent resolution.
use pg_worker_core::{git::git_bytes, host_command};
use std::{collections::BTreeSet, path::Path, process::Command, time::Duration};

/// Read immutable Git output without applying replacement refs.
pub(super) fn read(root: &Path, args: &[&str]) -> Result<String, String> {
    let args: Vec<_> = ["--no-replace-objects"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    let raw = git_bytes(root, &args).map_err(|error| error.to_string())?;
    String::from_utf8(raw).map_err(|error| error.to_string())
}

/// List regular Git tree entries with their unambiguous names.
pub(super) fn tree_entries(
    root: &Path,
    revision: &str,
    path: &str,
) -> Result<Vec<(String, String)>, String> {
    let path = format!(":(literal){path}");
    read(
        root,
        &["ls-tree", "-rz", "--full-tree", revision, "--", &path],
    )?
    .split_terminator('\0')
    .map(|entry| {
        let (metadata, path) = entry.split_once('\t').ok_or("invalid Git tree listing")?;
        Ok((metadata.into(), path.into()))
    })
    .collect()
}

/// Read one source blob and distinguish absence from an unreadable object.
pub(super) fn read_blob(root: &Path, revision: &str, path: &str) -> Result<Option<String>, String> {
    let entries = tree_entries(root, revision, path)?;
    let Some((meta, _)) = entries.iter().find(|(_, name)| name == path) else {
        return if entries.is_empty() {
            Ok(None)
        } else {
            Err(format!("{revision}:{path} is a directory"))
        };
    };
    let mut fields = meta.split_whitespace();
    if !matches!(fields.next(), Some("100644" | "100755")) || fields.next() != Some("blob") {
        return Err(format!("{revision}:{path} is not a regular file"));
    }
    read(
        root,
        &[
            "cat-file",
            "blob",
            fields.next().ok_or("Git blob without an object ID")?,
        ],
    )
    .map(Some)
}

/// Restrict policy and audit inputs to immutable full Git object names.
pub(super) fn oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug)]
pub(super) struct PathChange {
    pub(super) old: String,
    pub(super) new: String,
}

/// Decode changes with Git's rename detection and literal NUL-delimited names.
pub(super) fn changes(root: &Path, old: &str, new: &str) -> Result<Vec<PathChange>, String> {
    let data = read(
        root,
        &[
            "diff",
            "--name-status",
            "--no-ext-diff",
            "--find-renames",
            "-z",
            old,
            new,
            "--",
        ],
    )?;
    let mut fields = data.split_terminator('\0');
    let mut paths = Vec::new();
    while let Some(status) = fields.next() {
        let first = fields.next().ok_or("missing Git diff path")?;
        let second = if status.starts_with('R') {
            fields.next().ok_or("missing Git rename destination")?
        } else {
            first
        };
        if first.is_empty()
            || second.is_empty()
            || !matches!(
                status.as_bytes().first(),
                Some(b'A' | b'D' | b'M' | b'R' | b'T')
            )
        {
            return Err("invalid Git test diff path or status".into());
        }
        paths.push(PathChange {
            old: first.into(),
            new: second.into(),
        });
    }
    Ok(paths)
}

/// Reconstruct the resolution's automatic tree and conflict paths without checking out either parent.
pub(super) fn replay(
    root: &Path,
    first: &str,
    second: &str,
) -> Result<(String, BTreeSet<String>), String> {
    let output = host_command::capture(
        Command::new("git").current_dir(root).args([
            "--no-replace-objects",
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
            first,
            second,
        ]),
        Duration::from_secs(30),
    )
    .map_err(|error| error.to_string())?;
    let text = String::from_utf8(output.stdout).map_err(|error| error.to_string())?;
    let mut fields = text.split_terminator('\0');
    let tree = fields
        .next()
        .filter(|id| oid(id))
        .ok_or("missing Git replay tree")?;
    match output.status.code() {
        Some(0) => Ok((tree.into(), BTreeSet::new())),
        Some(1) => Ok((
            tree.into(),
            fields
                .take_while(|path| !path.is_empty())
                .map(str::to_owned)
                .collect(),
        )),
        _ => Err(format!(
            "Git merge replay failed for {first} and {second}: {}",
            output.status
        )),
    }
}
