//! Compare immutable Git trees and reconstruct a two-parent resolution.
use pg_worker_core::{git::git_bytes, host_command};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
    time::Duration,
};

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
    let literal = format!(":(literal){path}");
    let mut args = vec!["ls-tree", "-rz", "--full-tree", revision, "--"];
    if !path.is_empty() {
        args.push(&literal);
    }
    read(root, &args)?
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
    .map_err(|error| format!("{revision}:{path}: {error}"))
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
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(format!(
            "Git merge replay failed for {first} and {second}: {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|error| format!("Git merge replay for {first} and {second}: {error}"))?;
    let mut fields = text.split_terminator('\0');
    let tree = fields.next().filter(|id| oid(id)).ok_or_else(|| {
        format!(
            "missing Git replay tree for {first} and {second}: {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })?;
    match output.status.code() {
        Some(0) => Ok((tree.into(), BTreeSet::new())),
        Some(1) => Ok((
            tree.into(),
            fields
                .take_while(|path| !path.is_empty())
                .map(str::to_owned)
                .collect(),
        )),
        _ => unreachable!("Git replay status checked before decoding"),
    }
}

/// Find files importing changed Python modules, with conftest changes applying to descendants.
pub(super) fn python_consumers(
    root: &Path,
    old: &str,
    changes: &[PathChange],
) -> Result<BTreeSet<String>, String> {
    let mut dirty: BTreeSet<_> = changes
        .iter()
        .flat_map(|change| [&change.old, &change.new])
        .filter(|file| file.ends_with(".py"))
        .cloned()
        .collect();
    let mut pending = dirty.clone();
    let mut hits = BTreeSet::new();
    let mut searched = BTreeSet::new();
    let mut conftests = BTreeMap::new();
    while !pending.is_empty() {
        let mut patterns = BTreeSet::new();
        for file in std::mem::take(&mut pending) {
            let path = Path::new(&file);
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default();
            if name == "conftest" {
                let parent = path
                    .parent()
                    .and_then(|path| path.to_str())
                    .unwrap_or_default();
                if !conftests.contains_key(parent) {
                    conftests.insert(parent.to_owned(), tree_entries(root, old, parent)?);
                }
            }
            let symbol = if name == "__init__" {
                path.parent()
                    .and_then(Path::file_name)
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
            } else {
                name
            };
            if !symbol.is_empty() && searched.insert(symbol.to_owned()) {
                patterns.insert(symbol.to_owned());
            }
        }
        if patterns.is_empty() {
            continue;
        }
        let options = patterns.iter().flat_map(|name| ["-e", name.as_str()]);
        let result = host_command::capture(
            Command::new("git")
                .current_dir(root)
                .args([
                    "--no-replace-objects",
                    "grep",
                    "--full-name",
                    "-l",
                    "-z",
                    "-F",
                ])
                .args(options)
                .args([old, "--", "*.py"]),
            Duration::from_secs(30),
        )
        .map_err(|error| error.to_string())?;
        if !matches!(result.status.code(), Some(0 | 1)) {
            return Err(format!(
                "Git collection dependency search at {old}: {}: {}",
                result.status,
                String::from_utf8_lossy(&result.stderr).trim()
            ));
        }
        let text = String::from_utf8(result.stdout).map_err(|error| format!("{old}: {error}"))?;
        for entry in text.split_terminator('\0') {
            let (_, file) = entry
                .split_once(':')
                .ok_or("missing Git collection source path")?;
            hits.insert(file.to_owned());
            if dirty.insert(file.to_owned()) {
                pending.insert(file.to_owned());
            }
        }
    }
    hits.extend(conftests.into_values().flatten().map(|(_, path)| path));
    Ok(hits)
}
