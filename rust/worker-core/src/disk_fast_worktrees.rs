use super::{disposable_caches, git_by, scan, Report};
use std::{
    io,
    path::Path,
    time::{Duration, SystemTime},
};

#[cfg(target_os = "linux")]
pub fn registered(
    repo: &Path,
    end: std::time::Instant,
) -> io::Result<Vec<(std::path::PathBuf, bool, bool)>> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, process::Command};
    let output = crate::host_command::output_before(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["worktree", "list", "--porcelain", "-z"]),
        super::GIT_LIMIT,
        Some(end),
    )?;
    let mut rows = Vec::new();
    let mut fields = output.split(|byte| *byte == 0);
    while let Some(field) = fields.next().filter(|field| !field.is_empty()) {
        let Some(path) = field.strip_prefix(b"worktree ") else {
            return Err(io::Error::other("invalid Git worktree listing"));
        };
        let path = std::path::PathBuf::from(OsStr::from_bytes(path));
        let (mut locked, mut detached) = (false, false);
        for field in fields.by_ref().take_while(|field| !field.is_empty()) {
            locked |= field == b"locked" || field.starts_with(b"locked ");
            detached |= field == b"detached";
        }
        rows.push((path, locked, detached));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(rows)
}

/// Remove a clean idle fast-check worktree through the shared cleanup journal.
#[allow(clippy::too_many_arguments)]
pub(super) fn remove_old_fast_tree(
    repo: &Path,
    path: &Path,
    now: SystemTime,
    apply: bool,
    state: Option<&Path>,
    report: &mut Report,
    end: Option<std::time::Instant>,
    unlink: &dyn Fn() -> bool,
    safe_to_remove: &impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<()> {
    let (bytes, newest) = scan(path)?;
    if now.duration_since(newest).unwrap_or_default() <= Duration::from_secs(2 * 3600) {
        return Ok(());
    }
    let _lock = crate::worktree::mutation_lock(repo).map_err(io::Error::other)?;
    if disposable_caches(path, report, end)?.is_none() {
        return Ok(());
    }
    if git_by(
        path,
        &[
            "for-each-ref",
            "--count=1",
            "--contains=HEAD",
            "--format=%(refname)",
        ],
        end,
    )?
    .trim()
    .is_empty()
    {
        report.skipped.push(format!(
            "{}: detached HEAD has no retaining ref",
            path.display()
        ));
        return Ok(());
    }
    if !safe_to_remove(path)? {
        report
            .skipped
            .push(format!("{}: active work or build", path.display()));
        return Ok(());
    }
    crate::cleanup_policy::Policy::load()?.check_until(path, Some(repo), end)?;
    if apply {
        let rule = "idle-fast-worktree";
        crate::cleanup_policy::remove_until(path, Some(repo), state, rule, end, || {
            let path = path
                .to_str()
                .ok_or_else(|| io::Error::other("non-UTF8 worktree path"))?;
            crate::cleanup_policy::last_step(end, unlink, || {
                crate::git::git(repo, &["worktree", "remove", "--", path])
                    .map(drop)
                    .map_err(io::Error::other)
            })
        })?;
        report.freed_bytes = report.freed_bytes.saturating_add(bytes);
    } else {
        report.projected.project(path, bytes);
    }
    report.actions.push(format!(
        "{} fast-check worktree {} bytes={bytes}",
        if apply { "removed" } else { "would-remove" },
        path.display(),
    ));
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn ignored_caches(
    tree: &Path,
    end: std::time::Instant,
) -> io::Result<Vec<std::path::PathBuf>> {
    let specs = "ls-files --others --ignored --exclude-standard --directory -z -- target node_modules :(glob)**/__pycache__ :(glob)**/.pytest_cache";
    let args: Vec<_> = specs.split_ascii_whitespace().collect();
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let raw = crate::main_target::git_until(tree, &args, end)?;
    let entries = raw
        .split(|&b| b == 0)
        .filter_map(|name| name.strip_suffix(b"/"));
    Ok(entries
        .filter_map(|name| {
            let path = Path::new(OsStr::from_bytes(name));
            let python = matches!(
                path.file_name().and_then(OsStr::to_str),
                Some("__pycache__" | ".pytest_cache")
            );
            (python || matches!(name, b"target" | b"node_modules")).then(|| tree.join(path))
        })
        .collect())
}

/// List only ignored dependency directories for the hand-writer pressure provider.
#[cfg(target_os = "linux")]
pub(super) fn ignored_node_modules(
    tree: &Path,
    end: std::time::Instant,
) -> io::Result<Vec<std::path::PathBuf>> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let args = [
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
        "--",
        "node_modules",
        ":(glob)**/node_modules",
        ":(exclude,icase,glob)**/*basic-analysis*/**",
        ":(exclude,icase,glob)**/*basic_analysis*/**",
    ];
    let raw = crate::main_target::git_until(tree, &args, end)?;
    Ok(raw
        .split(|&byte| byte == 0)
        .filter_map(|name| name.strip_suffix(b"/"))
        .map(|name| Path::new(OsStr::from_bytes(name)))
        .filter(|path| path.file_name() == Some(OsStr::new("node_modules")))
        .filter(|path| {
            !path
                .ancestors()
                .any(crate::disk_hygiene::reserved_component)
        })
        .map(|path| tree.join(path))
        .collect())
}
