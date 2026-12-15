//! Read stable per-entry patches and their ownership from pinned Git objects.
use super::{valid_diff_path, MeasuredPatch, DEFAULT_DIFF_CAP};
use crate::workspace_resolver::{git_command, git_output_until};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

fn read(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut command = git_command(root);
    command
        .args([
            "--no-replace-objects",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(args);
    let (status, bytes) = git_output_until(
        &mut command,
        Instant::now() + Duration::from_secs(10),
        64 * 1024 * 1024,
    )
    .map_err(|error| format!("review Git {}: {error}", args[0]))?;
    if status.success() {
        Ok(bytes)
    } else {
        Err(format!("review Git {}: {status}", args[0]))
    }
}

fn names(bytes: &[u8]) -> Result<Vec<Vec<String>>, String> {
    let mut fields = bytes.split(|&b| b == 0).filter(|field| !field.is_empty());
    let mut files = Vec::new();
    while let Some(status) = fields.next() {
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
        files.push(paths);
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
        for path in names(&paths)?.into_iter().flatten() {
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
    measure_patches(root, base, head, scope, DEFAULT_DIFF_CAP, true)
}

/// Read inline evidence, omitting binary payloads and files beyond the selected leg's byte cap.
pub fn measure_inline_patches(
    root: &Path,
    base: &str,
    head: &str,
    scope: Option<&[String]>,
    cap: usize,
) -> Result<Vec<MeasuredPatch>, String> {
    measure_patches(root, base, head, scope, cap, false)
}

/// Measure changes against the merge base used by the three-dot diff.
fn measure_patches(
    root: &Path,
    base: &str,
    head: &str,
    scope: Option<&[String]>,
    omit_over: usize,
    include_owners: bool,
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
    let paths = read(
        root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--name-status",
            "-z",
            "--find-renames",
            &range,
            "--",
        ],
    )?;
    let owners = if include_owners {
        owners(root, &format!("{base}..{head}"))?
    } else {
        BTreeMap::new()
    };
    let merge_base = read(root, &["merge-base", base, head])?;
    let merge_base = std::str::from_utf8(&merge_base).map_err(|_| "invalid merge base")?;
    let before = blob_sizes(root, merge_base.trim())?;
    let after = blob_sizes(root, head)?;
    names(&paths)?
        .into_iter()
        .filter(|paths| scope.is_none_or(|scope| paths.iter().any(|path| scope.contains(path))))
        .map(|paths| {
            let mut args = vec![
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--find-renames",
                "--unified=3",
                &range,
                "--",
            ];
            args.extend(paths.iter().map(String::as_str));
            let sizes = paths.iter().map(|path| {
                (
                    path,
                    before.get(path.as_bytes()),
                    after.get(path.as_bytes()),
                )
            });
            let oversized = sizes
                .clone()
                .any(|(_, old, new)| old.into_iter().chain(new).any(|&size| size > omit_over));
            // Avoid asking Git to render blobs we already know cannot be included.
            let patch = if oversized {
                Vec::new()
            } else {
                read(root, &args)?
            };
            let binary = patch
                .split(|&byte| byte == b'\n')
                .any(|line| line.starts_with(b"Binary files ") && line.ends_with(b" differ"));
            let omitted = oversized || binary || patch.len() > omit_over;
            let bytes = if omitted {
                let mut summary = Vec::new();
                use std::io::Write;
                let reason = if binary {
                    "binary"
                } else {
                    "above the inline byte limit"
                };
                let describe = |size: Option<&usize>| {
                    size.map_or_else(|| "absent".into(), |size| format!("{size} bytes"))
                };
                for (path, old, new) in sizes {
                    writeln!(
                        summary,
                        "{path} ({}, formerly {}): diff omitted ({reason}).",
                        describe(new),
                        describe(old)
                    )
                    .expect("write to memory");
                }
                summary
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
        .collect()
}

/// Read object sizes in bulk without opening file contents or interpreting paths as revisions.
fn blob_sizes(root: &Path, revision: &str) -> Result<BTreeMap<Vec<u8>, usize>, String> {
    let tree = read(root, &["ls-tree", "-r", "-l", "-z", revision])?;
    let mut sizes = BTreeMap::new();
    for entry in tree
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let separator = entry
            .iter()
            .position(|&byte| byte == b'\t')
            .ok_or("invalid Git tree")?;
        let metadata = std::str::from_utf8(&entry[..separator]).map_err(|_| "invalid Git tree")?;
        let mut fields = metadata.split_ascii_whitespace();
        if fields.nth(1) == Some("blob") {
            let size = fields
                .nth(1)
                .and_then(|size| size.parse().ok())
                .ok_or("invalid Git blob size")?;
            sizes.insert(entry[separator + 1..].to_vec(), size);
        }
    }
    Ok(sizes)
}
