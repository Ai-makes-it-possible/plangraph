//! Bounded, registry-rooted diff reads. Never consult adapter cwd.
use crate::prompt::InlineDiffError;
use pg_worker_core::{
    hosts::RepoEntry, review_split::has_git_binary_patch, workspace::DiffRef, workspace_resolver,
};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

fn diff_command(
    repo: &RepoEntry,
    diff: &DiffRef,
    options: &[&str],
) -> Result<Command, InlineDiffError> {
    ensure_diff_commits(repo, diff)?;
    let mut cmd = workspace_resolver::git_command(Path::new(&repo.root));
    cmd.args([
        "--no-replace-objects",
        "--literal-pathspecs",
        "-c",
        "core.hooksPath=",
        "-c",
        "core.fsmonitor=false",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
    ]);
    cmd.args(options)
        .args([&format!("{}...{}", diff.base_sha, diff.head_sha), "--"]);
    if let Some(paths) = &diff.paths {
        cmd.args(paths);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    Ok(cmd)
}

pub(crate) fn has_diff(repo: &RepoEntry, diff: &DiffRef) -> Result<bool, InlineDiffError> {
    let mut cmd = diff_command(repo, diff, &["--quiet"])?;
    let mut child = cmd
        .stdout(Stdio::null())
        .spawn()
        .map_err(|_| InlineDiffError::Git)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let completed = wait_before_deadline(deadline, Instant::now, std::thread::sleep, || {
        child.try_wait().map(|status| status.is_some())
    });
    if !matches!(completed, Ok(true)) {
        let _ = reap_after_kill(&mut child, std::process::Child::kill);
        return Err(InlineDiffError::Git);
    }
    match child.wait().ok().and_then(|status| status.code()) {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(InlineDiffError::Git),
    }
}

/// Read the complete patch within the byte cap, applying any literal paths to Git.
pub(crate) fn read_diff(
    repo: &RepoEntry,
    diff: &DiffRef,
    cap: usize,
) -> Result<Vec<u8>, InlineDiffError> {
    let mut cmd = diff_command(repo, diff, &["--no-color", "--binary"])?;
    collect_diff(
        cmd.spawn().map_err(|_| InlineDiffError::Git)?,
        cap,
        Duration::from_secs(10),
    )
}

/// Render a complete inline patch or refuse evidence that requires repository tools.
pub(crate) fn read_inline_diff(
    repo: &RepoEntry,
    diff: &DiffRef,
    cap: usize,
) -> Result<Vec<u8>, InlineDiffError> {
    let bytes = read_diff(repo, diff, cap)?;
    if has_git_binary_patch(&bytes) {
        return Err(InlineDiffError::BinaryPatch);
    }
    Ok(bytes)
}

/// Validate the comparison and ensure both pinned commits are present in its registry entry.
fn ensure_diff_commits(repo: &RepoEntry, diff: &DiffRef) -> Result<(), InlineDiffError> {
    validate(diff)?;
    for sha in [&diff.base_sha, &diff.head_sha] {
        workspace_resolver::ensure_commit(repo, sha, Duration::from_secs(10))
            .map_err(|_| InlineDiffError::Git)?;
    }
    Ok(())
}

pub(crate) fn list_changed_files(
    repo: &RepoEntry,
    diff: &DiffRef,
) -> Result<Vec<String>, InlineDiffError> {
    let mut cmd = diff_command(repo, diff, &["--no-renames", "--name-only", "-z"])?;
    let bytes = collect_diff(
        cmd.spawn().map_err(|_| InlineDiffError::Git)?,
        16 * 1024 * 1024,
        Duration::from_secs(10),
    )
    .map_err(|e| match e {
        InlineDiffError::TooLarge => InlineDiffError::Git,
        other => other,
    })?;
    changed_names(bytes)
}

/// Decode Git's NUL-delimited names without losing bytes that could affect policy.
fn changed_names(bytes: Vec<u8>) -> Result<Vec<String>, InlineDiffError> {
    bytes
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| {
            std::str::from_utf8(s)
                .map(str::to_owned)
                .map_err(|_| InlineDiffError::Git)
        })
        .collect()
}

/// Read names from the adapter's local merge-base comparison under a byte and time bound.
pub(crate) fn route_paths(reference: &serde_json::Value) -> Result<Vec<String>, InlineDiffError> {
    let root = reference["repo"]
        .as_str()
        .map(Path::new)
        .filter(|root| root.is_absolute())
        .ok_or(InlineDiffError::Git)?;
    let revision = |field| {
        reference[field]
            .as_str()
            .filter(|rev| !rev.trim().is_empty())
            .ok_or(InlineDiffError::InvalidDiffRef)
    };
    let base = revision("base")?;
    let head = revision("head")?;
    let mut cmd = workspace_resolver::git_command(root);
    cmd.args([
        "--no-replace-objects",
        "--literal-pathspecs",
        "-c",
        "core.fsmonitor=false",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--name-only",
        "--no-renames",
        "-z",
        "--end-of-options",
        &format!("{base}...{head}"),
        "--",
    ]);
    if let Some(paths) = reference.get("paths") {
        let paths = paths
            .as_array()
            .filter(|paths| !paths.is_empty())
            .ok_or(InlineDiffError::InvalidDiffRef)?;
        for path in paths {
            cmd.arg(
                path.as_str()
                    .filter(|path| pg_worker_core::review_split::valid_diff_path(path))
                    .ok_or(InlineDiffError::InvalidDiffRef)?,
            );
        }
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    changed_names(collect_diff(
        cmd.spawn().map_err(|_| InlineDiffError::Git)?,
        16 * 1024 * 1024,
        Duration::from_secs(10),
    )?)
}

pub(crate) fn collect_diff(
    child: std::process::Child,
    cap: usize,
    timeout: Duration,
) -> Result<Vec<u8>, InlineDiffError> {
    collect_diff_with_clock(child, cap, timeout, Instant::now, std::thread::sleep)
}

// Clock/sleep injection proves the EOF bound without scheduler-dependent timing.
fn collect_diff_with_clock(
    child: std::process::Child,
    cap: usize,
    timeout: Duration,
    now: impl Fn() -> Instant,
    sleep: impl Fn(Duration),
) -> Result<Vec<u8>, InlineDiffError> {
    collect_diff_with_poll(
        child,
        cap,
        timeout,
        now,
        sleep,
        std::process::Child::try_wait,
    )
}

fn collect_diff_with_poll(
    mut child: std::process::Child,
    cap: usize,
    timeout: Duration,
    now: impl Fn() -> Instant,
    sleep: impl Fn(Duration),
    mut poll: impl FnMut(&mut std::process::Child) -> std::io::Result<Option<std::process::ExitStatus>>,
) -> Result<Vec<u8>, InlineDiffError> {
    let deadline = now() + timeout;
    let mut exited = None;
    // Capture every collection error before cleanup, including missing stdout
    // and either try_wait observation. Child's Drop does not kill or reap it.
    let collected = (|| {
        let mut stdout = child.stdout.take().ok_or(InlineDiffError::Git)?;
        let (tx, rx) = mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = stdout
                .by_ref()
                .take(cap.saturating_add(1) as u64)
                .read_to_end(&mut bytes);
            // Stop at cap+1: an oversized healthy producer need not reach EOF.
            // The collector terminates/reaps its owned child before returning.
            drop(stdout);
            let _ = tx.send(result.map(|_| bytes));
        });
        let result = rx.recv_timeout(deadline.saturating_duration_since(now()));
        exited = poll(&mut child).map_err(|_| InlineDiffError::Git)?;
        let bytes = result
            .map_err(|_| InlineDiffError::Git)?
            .map_err(|_| InlineDiffError::Git)?;
        if bytes.len() > cap {
            return Err(InlineDiffError::TooLarge);
        }
        let completed = wait_before_deadline(deadline, now, sleep, || {
            exited = poll(&mut child)?;
            Ok(exited.is_some() && reader.is_finished())
        })
        .map_err(|_| InlineDiffError::Git)?;
        // An escaped descendant may still hold stdout. Detach on failure; do
        // not wait for its EOF or grant another grace period after the deadline.
        if !completed {
            return Err(InlineDiffError::Git);
        }
        // is_finished makes this join nonblocking within the original budget.
        reader.join().map_err(|_| InlineDiffError::Git)?;
        Ok(bytes)
    })();
    let status = reap_after_kill(&mut child, |child| {
        // This group was created by this invocation; never signal a registry process.
        // A failed cleanup poll is not evidence of exit: still terminate before wait.
        if exited.is_none() && !matches!(poll(child), Ok(Some(_))) {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            return child.kill();
        }
        Ok(())
    })
    .map_err(|_| InlineDiffError::Git)?;
    let bytes = collected?;
    if !status.success() {
        return Err(InlineDiffError::Git);
    }
    Ok(bytes)
}

fn wait_before_deadline(
    deadline: Instant,
    now: impl Fn() -> Instant,
    sleep: impl Fn(Duration),
    mut complete: impl FnMut() -> std::io::Result<bool>,
) -> std::io::Result<bool> {
    loop {
        // One sample per observation; never retime an accepted completion.
        let observed = now();
        if complete()? {
            return Ok(observed < deadline);
        }
        let remaining = deadline.saturating_duration_since(observed);
        if remaining.is_zero() {
            return Ok(false);
        }
        sleep(remaining.min(Duration::from_millis(5)));
    }
}

fn reap_after_kill(
    child: &mut std::process::Child,
    kill: impl FnOnce(&mut std::process::Child) -> std::io::Result<()>,
) -> std::io::Result<std::process::ExitStatus> {
    // Exit can race termination (including a preceding group signal). Never
    // propagate a kill error before waiting and reaping the owned child.
    let _ = kill(child);
    child.wait()
}

/// The models named by the `Writer` trailers of the head commit (first word of each trailer value).
pub(crate) fn head_writers(
    repo: &RepoEntry,
    diff: &DiffRef,
) -> Result<Vec<String>, InlineDiffError> {
    head_writers_with_timeout(repo, diff, Duration::from_secs(30))
}

pub(crate) fn head_writers_with_timeout(
    repo: &RepoEntry,
    diff: &DiffRef,
    timeout: Duration,
) -> Result<Vec<String>, InlineDiffError> {
    head_writers_with(
        repo,
        diff,
        timeout,
        Instant::now,
        workspace_resolver::ensure_commit_until,
    )
}

pub(crate) fn head_writers_with(
    repo: &RepoEntry,
    diff: &DiffRef,
    timeout: Duration,
    now: impl Fn() -> Instant,
    ensure: impl FnOnce(
        &RepoEntry,
        &str,
        Duration,
        Instant,
    ) -> Result<(), workspace_resolver::ResolveError>,
) -> Result<Vec<String>, InlineDiffError> {
    validate(diff)?;
    let deadline = now() + timeout;
    ensure(repo, &diff.head_sha, Duration::from_secs(10), deadline)
        .map_err(|_| InlineDiffError::Git)?;
    local_head_writers(
        Path::new(&repo.root),
        &diff.head_sha,
        deadline.min(now() + Duration::from_secs(10)),
    )
}

/// Read Writer trailers from the same pinned commit object used for the patch.
pub(crate) fn local_head_writers(
    root: &Path,
    head: &str,
    deadline: Instant,
) -> Result<Vec<String>, InlineDiffError> {
    let mut cmd = workspace_resolver::git_command(root);
    cmd.args([
        "--no-replace-objects",
        "-c",
        "core.hooksPath=",
        "log",
        "-1",
        "--no-color",
        "--format=%(trailers:key=Writer,valueonly,unfold)",
        head,
        "--",
    ]);
    let (status, stdout) = workspace_resolver::git_output_until(&mut cmd, deadline, 64 * 1024)
        .map_err(|_| InlineDiffError::Git)?;
    if !status.success() {
        return Err(InlineDiffError::Git);
    }
    Ok(String::from_utf8_lossy(&stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect())
}

pub(crate) fn validate(diff: &DiffRef) -> Result<(), InlineDiffError> {
    let id = diff.repo_id.as_bytes();
    let valid = !id.is_empty()
        && id.len() <= 64
        && id[0].is_ascii_alphanumeric()
        && id
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(b))
        && [&diff.base_sha, &diff.head_sha].iter().all(|s| {
            s.len() == 40
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        && diff.paths.as_ref().is_none_or(|paths| {
            !paths.is_empty()
                && paths
                    .iter()
                    .all(|p| pg_worker_core::review_split::valid_diff_path(p))
        });
    if valid {
        Ok(())
    } else {
        Err(InlineDiffError::InvalidDiffRef)
    }
}

#[cfg(test)]
#[path = "prompt_git_tests.rs"]
mod tests;
