//! Read stable per-entry patches and their ownership from pinned Git objects.
use super::part_client::PathClaims;
use super::{
    valid_diff_path, MeasuredPatch, ReviewOwnership, ReviewPathOwnership, DEFAULT_DIFF_CAP,
};
use crate::lane_delete::valid_sha;
use crate::workspace_resolver::{git_command, git_output_until};
use std::{
    collections::{BTreeMap, BTreeSet},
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
            return names(&raw, None);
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
fn names(bytes: &[u8], combined_parents: Option<usize>) -> Result<Vec<DiffEntry>, String> {
    let mut fields = bytes.split(|&b| b == 0).filter(|field| !field.is_empty());
    let mut files = Vec::new();
    while let Some(status) = fields.next() {
        let status = status.rsplit(|&byte| byte == b' ').next().unwrap_or(status);
        let count = combined_parents.map_or_else(
            || {
                if status.starts_with(b"R") || status.starts_with(b"C") {
                    2
                } else {
                    1
                }
            },
            |parents| parents + 1,
        );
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

/// Keep all candidate owners and preserve the planner's whole-range grouping fallback.
fn owners(root: &Path, range: &str) -> Result<(BTreeMap<String, PathClaims>, bool), String> {
    let log = read(
        root,
        &[
            "log",
            "-z",
            "--topo-order",
            "--reverse",
            "--format=%H%x00%P%x00%(trailers:key=Plan-Item,valueonly,separator=%x1f,unfold)",
            range,
            "--",
        ],
    )?;
    let records = log.strip_suffix(&[0]).unwrap_or(&log);
    let mut fields = records.split(|&b| b == 0);
    let mut owners = BTreeMap::<String, PathClaims>::new();
    let mut groupable = true;
    let mut rename_edges = Vec::new();
    if log.is_empty() {
        return Ok((owners, groupable));
    }
    while let Some(sha) = fields.next() {
        let sha = std::str::from_utf8(sha).map_err(|_| "invalid Git commit")?;
        if !valid_sha(sha) {
            return Err("invalid Git commit".into());
        }
        let parents = fields.next().ok_or("missing Git parents")?;
        let trailers = fields.next().ok_or("missing Plan-Item field")?;
        let trailers = std::str::from_utf8(trailers).map_err(|_| "invalid Plan-Item")?;
        // A merge can introduce resolution changes without a single owning commit.
        let origin = PathClaims::from_trailers(trailers, parents.contains(&b' '));
        let merge = parents.contains(&b' ');
        let mut args = vec!["diff-tree"];
        if merge {
            args.extend(["--cc", "--combined-all-paths"]);
        } else {
            args.push("--root");
        }
        args.extend([
            "--no-commit-id",
            "-r",
            "--name-status",
            "-z",
            "--find-renames",
            sha,
            "--",
        ]);
        let paths = read(root, &args)?;
        for entry in names(
            &paths,
            merge.then(|| parents.split(|byte| *byte == b' ').count()),
        )? {
            if let Some((destination, originals)) = entry.paths.split_last() {
                for source in originals.iter().filter(|source| *source != destination) {
                    rename_edges.push((source.clone(), destination.clone()));
                }
            }
            let mut touched = origin.clone();
            for path in &entry.paths {
                if let Some(previous) = owners.get(path) {
                    touched.include(previous);
                }
            }
            groupable &= touched.is_owned();
            for path in entry.paths {
                owners.insert(path, touched.clone());
            }
        }
    }
    // Propagate later changes through every name of a renaming chain, even
    // when the final tree diff contains only the deletion of its original name.
    let mut aliases = BTreeMap::<String, BTreeSet<String>>::new();
    for (from, to) in rename_edges {
        aliases.entry(from.clone()).or_default().insert(to.clone());
        aliases.entry(to).or_default().insert(from);
    }
    while let Some(start) = aliases.keys().next().cloned() {
        let mut component = BTreeSet::new();
        let mut pending = vec![start];
        let mut claims = PathClaims::default();
        while let Some(path) = pending.pop() {
            if !component.insert(path.clone()) {
                continue;
            }
            if let Some(neighbors) = aliases.remove(&path) {
                pending.extend(neighbors);
            }
            if let Some(previous) = owners.get(&path) {
                claims.include(previous);
            }
        }
        groupable &= claims.is_owned();
        for path in component {
            owners.insert(path, claims.clone());
        }
    }
    Ok((owners, groupable))
}

/// Measure the exact range, keeping a rename together even when only one name is in scope.
pub fn measure_review_patches(
    root: &Path,
    base: &str,
    head: &str,
    scope: Option<&[String]>,
) -> Result<Vec<MeasuredPatch>, String> {
    measure_review_patches_and_ownership(root, base, head, scope).map(|(patches, _)| patches)
}

/// Refuse a comparison that Git would silently move to a different merge base.
pub fn require_review_ancestor(root: &Path, base: &str, head: &str) -> Result<(), String> {
    if !valid_sha(base) || !valid_sha(head) {
        return Err("review requires pinned Git commits".into());
    }
    let mut git = command(root, &["merge-base", "--is-ancestor", base, head]);
    let (status, _) = git_output_until(&mut git, Instant::now() + Duration::from_secs(10), 1024)
        .map_err(|error| format!("review ancestry unavailable: {error}"))?;
    match status.code() {
        Some(0) => Ok(()),
        Some(1) => Err("review base is not an ancestor of head".into()),
        _ => Err("review ancestry unavailable".into()),
    }
}

/// Return patches and ownership from the same pinned comparison and rename decisions.
pub fn measure_review_patches_and_ownership(
    root: &Path,
    base: &str,
    head: &str,
    scope: Option<&[String]>,
) -> Result<(Vec<MeasuredPatch>, ReviewOwnership), String> {
    if scope
        .is_some_and(|scope| scope.is_empty() || !scope.iter().all(|path| valid_diff_path(path)))
    {
        return Err("invalid review path scope".into());
    }
    require_review_ancestor(root, base, head)?;
    let range = format!("{base}..{head}");
    let mut diff = diff_stream(root, &range)?;
    let entries = read_entries(&mut diff)?;
    if entries.is_empty() {
        return Ok((Vec::new(), BTreeMap::new()));
    }
    let (owners, groupable) = owners(root, &range)?;
    let mut line = Vec::new();
    diff.read_until(b'\n', &mut line)
        .map_err(|error| error.to_string())?;
    let mut membership = BTreeMap::new();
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
                summarize_patch(root, base, head, &paths, reason)?
            } else {
                patch
            };
            let mut combined = PathClaims::default();
            for path in &paths {
                if let Some(origin) = owners.get(path) {
                    combined.include(origin);
                } else {
                    combined.unattributed = true;
                }
            }
            let binding = combined.binding();
            let item = match &binding {
                ReviewPathOwnership::Owned(item) if groupable => Some(item.clone()),
                _ => None,
            };
            for path in &paths {
                membership.insert(path.clone(), binding.clone());
            }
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
    Ok((files, membership))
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
