//! Read stable per-entry patches and their ownership from pinned Git objects.
use super::{valid_diff_path, MeasuredPatch, DEFAULT_DIFF_CAP};
use crate::workspace_resolver::{git_command, git_output_until};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Seek},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_ENTRY_BYTES: usize = 64 * 1024 * 1024;

/// Use the same pinned-object and literal-path rules for all review Git reads.
fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = git_command(root);
    command
        .args([
            "--no-replace-objects",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(args)
        .env("LC_ALL", "C");
    command
}

/// Read Git metadata under the review's per-command deadline and byte cap.
fn read(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let (status, bytes) = git_output_until(
        &mut command(root, args),
        Instant::now() + Duration::from_secs(10),
        MAX_ENTRY_BYTES,
    )
    .map_err(|error| format!("review Git {}: {error}", args[0]))?;
    if status.success() {
        Ok(bytes)
    } else {
        Err(format!("review Git {}: {status}", args[0]))
    }
}

/// Read the status table and patches from one Git process without capping the entire range
/// at the size allowed for one file. The temporary file also keeps child reaping bounded.
fn diff_stream(root: &Path, range: &str) -> Result<impl BufRead, String> {
    let mut output = tempfile::tempfile().map_err(|error| error.to_string())?;
    let mut git = command(
        root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--raw",
            "--patch",
            "-z",
            "--find-renames",
            "--submodule=short",
            "--unified=3",
            range,
            "--",
        ],
    );
    git.stdout(output.try_clone().map_err(|error| error.to_string())?)
        .stderr(Stdio::null());
    let status = crate::stall::status_until(&mut git, Instant::now() + Duration::from_secs(30))
        .map_err(|error| format!("review Git diff: {error}"))?;
    if !status.success() {
        return Err(format!("review Git diff: {status}"));
    }
    output.rewind().map_err(|error| error.to_string())?;
    Ok(BufReader::new(output))
}

/// The raw Git records end with an empty NUL-delimited field before the patch.
fn read_entries(diff: &mut impl BufRead) -> Result<Vec<DiffEntry>, String> {
    let mut raw = Vec::new();
    loop {
        let read = diff
            .read_until(0, &mut raw)
            .map_err(|error| error.to_string())?;
        if read == 1 && raw.last() == Some(&0) {
            return names(&raw);
        }
        if read == 0 || raw.last() != Some(&0) {
            return if raw.is_empty() {
                Ok(Vec::new())
            } else {
                Err("review Git diff has no patch section".into())
            };
        }
    }
}

/// Read one entry, keeping the next patch header as lookahead.
fn read_patch(
    diff: &mut impl BufRead,
    line: &mut Vec<u8>,
    sections: usize,
    in_scope: bool,
) -> Result<Vec<u8>, String> {
    let mut patch = Vec::new();
    for _ in 0..sections {
        if !line.starts_with(b"diff --git ") {
            return Err("review Git diff entries do not match its patches".into());
        }
        loop {
            if in_scope {
                if patch.len().saturating_add(line.len()) > MAX_ENTRY_BYTES {
                    return Err("review Git patch exceeds the per-entry byte limit".into());
                }
                patch.extend_from_slice(line);
            }
            line.clear();
            diff.read_until(b'\n', line)
                .map_err(|error| error.to_string())?;
            // Unified hunk content is prefixed with an indicator, so it cannot
            // be mistaken for a section header.
            if line.is_empty() || line.starts_with(b"diff --git ") {
                break;
            }
        }
    }
    Ok(patch)
}

struct DiffEntry {
    paths: Vec<String>,
    patch_count: usize,
}

/// Pair status records with their literal paths and the number of patch sections Git emits.
fn names(bytes: &[u8]) -> Result<Vec<DiffEntry>, String> {
    let mut fields = bytes.split(|&b| b == 0).filter(|field| !field.is_empty());
    let mut files = Vec::new();
    while let Some(status) = fields.next() {
        let status = status.rsplit(|&byte| byte == b' ').next().unwrap_or(status);
        let count = if status.starts_with(b"R") || status.starts_with(b"C") {
            2
        } else {
            1
        };
        let paths = (0..count)
            .map(|_| {
                fields
                    .next()
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                    .filter(|path| valid_diff_path(path))
                    .map(str::to_owned)
                    .ok_or_else(|| "invalid Git diff path".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        files.push(DiffEntry {
            paths,
            // Git writes a type change as a deletion followed by an addition.
            patch_count: if status == b"T" { 2 } else { 1 },
        });
    }
    Ok(files)
}

/// Group by item only when every commit has a single item and paths are disjoint between items.
fn owners(root: &Path, range: &str) -> Result<BTreeMap<String, String>, String> {
    let log = read(
        root,
        &[
            "log",
            "-z",
            "--format=%H%x00%(trailers:key=Plan-Item,valueonly,separator=%x2c,unfold)",
            range,
            "--",
        ],
    )?;
    let mut fields = log.split(|&b| b == 0);
    let mut owners = BTreeMap::new();
    while let (Some(sha), Some(item)) = (fields.next(), fields.next()) {
        let sha = std::str::from_utf8(sha).map_err(|_| "invalid Git commit")?;
        let item = std::str::from_utf8(item)
            .map_err(|_| "invalid Plan-Item")?
            .trim();
        if item.is_empty() || item.contains(',') {
            return Ok(BTreeMap::new());
        }
        let paths = read(
            root,
            &[
                "diff-tree",
                "--root",
                "--no-commit-id",
                "-r",
                "--name-status",
                "-z",
                "--no-renames",
                sha,
                "--",
            ],
        )?;
        for path in names(&paths)?.into_iter().flat_map(|entry| entry.paths) {
            if owners.entry(path).or_insert_with(|| item.to_owned()) != item {
                return Ok(BTreeMap::new());
            }
        }
    }
    Ok(owners)
}

/// Measure the exact range, keeping a rename together even when only one name is in scope.
pub fn measure_review_patches(
    root: &Path,
    base: &str,
    head: &str,
    scope: Option<&[String]>,
) -> Result<Vec<MeasuredPatch>, String> {
    if ![base, head]
        .into_iter()
        .all(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("review requires pinned Git commits".into());
    }
    if scope
        .is_some_and(|scope| scope.is_empty() || !scope.iter().all(|path| valid_diff_path(path)))
    {
        return Err("invalid review path scope".into());
    }
    let range = format!("{base}...{head}");
    let mut diff = diff_stream(root, &range)?;
    let entries = read_entries(&mut diff)?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let owners = owners(root, &format!("{base}..{head}"))?;
    let merge_base = read(root, &["merge-base", base, head])?;
    let merge_base = std::str::from_utf8(&merge_base)
        .map_err(|_| "invalid merge base")?
        .trim();
    let mut line = Vec::new();
    diff.read_until(b'\n', &mut line)
        .map_err(|error| error.to_string())?;
    let files = entries
        .into_iter()
        .filter_map(|entry| {
            let paths = entry.paths;
            let in_scope = scope.is_none_or(|scope| paths.iter().any(|path| scope.contains(path)));
            let patch = read_patch(&mut diff, &mut line, entry.patch_count, in_scope);
            match patch {
                Ok(patch) if in_scope => Some(Ok((paths, patch))),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            }
        })
        .map(|entry| {
            let (paths, patch) = entry?;
            let reason = if patch
                .split(|&byte| byte == b'\n')
                .any(|line| line.starts_with(b"Binary files ") && line.ends_with(b" differ"))
            {
                Some("binary")
            } else if patch
                .split_inclusive(|&byte| byte == b'\n')
                .any(|line| line.len() > DEFAULT_DIFF_CAP)
            {
                // The planner can split a large patch only at line boundaries.
                Some("patch line exceeds the byte limit")
            } else {
                None
            };
            let omitted = reason.is_some();
            let bytes = if let Some(reason) = reason {
                summarize_patch(root, merge_base, head, &paths, reason)?
            } else {
                patch
            };
            let item = owners
                .get(&paths[0])
                .filter(|item| paths.iter().all(|path| owners.get(path) == Some(item)))
                .cloned();
            let generated = paths.iter().all(|path| {
                path.split('/').any(|part| part == "generated") || path.contains(".generated.")
            }) || bytes.split(|&b| b == b'\n').any(|line| {
                line.starts_with(b"+") && line.windows(10).any(|text| text == b"@generated")
            });
            Ok(MeasuredPatch {
                paths,
                bytes,
                item,
                generated,
                omitted,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    if !line.is_empty() {
        return Err("review Git diff entries do not match its patches".into());
    }
    Ok(files)
}

/// Render an omitted patch's paths and the corresponding object sizes from each side.
fn summarize_patch(
    root: &Path,
    base: &str,
    head: &str,
    paths: &[String],
    reason: &str,
) -> Result<Vec<u8>, String> {
    let old_path = &paths[0];
    let new_path = paths.last().expect("diff entry has a path");
    let describe =
        |size: Option<usize>| size.map_or_else(|| "absent".into(), |size| format!("{size} bytes"));
    let old = describe(blob_size(root, base, old_path)?);
    let new = describe(blob_size(root, head, new_path)?);
    let entry = if old_path == new_path {
        format!("{new_path} ({new}, formerly {old})")
    } else {
        format!("{old_path} ({old}) -> {new_path} ({new})")
    };
    Ok(format!("{entry}: diff omitted ({reason}).\n").into_bytes())
}

/// Look up one literal path's size without walking unrelated tree entries.
fn blob_size(root: &Path, revision: &str, path: &str) -> Result<Option<usize>, String> {
    let tree = read(
        root,
        &["ls-tree", "-l", "-z", "--full-tree", revision, "--", path],
    )?;
    let tree = std::str::from_utf8(&tree).map_err(|_| "invalid Git tree")?;
    for entry in tree.split('\0').filter(|entry| !entry.is_empty()) {
        let (metadata, name) = entry.split_once('\t').ok_or("invalid Git tree")?;
        if name != path {
            continue;
        }
        let mut fields = metadata.split_ascii_whitespace();
        if fields.nth(1) == Some("blob") {
            return fields
                .nth(1)
                .and_then(|size| size.parse().ok())
                .map(Some)
                .ok_or_else(|| "invalid Git blob size".into());
        }
    }
    Ok(None)
}
