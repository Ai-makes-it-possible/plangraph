//! What the tick reads from the checkout: the tip of main, and the range and paths of one head.
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(60);
/// The messages of one range can be far longer than the ordinary output of a command.
const STDOUT_LIMIT: usize = 16 << 20;

/// Run Git with the service's own environment, which holds the credentials of a fetch.
fn run(repo: &Path, args: &[&str]) -> Result<Output, String> {
    capture(&mut command(repo, args), args[0])
}

/// Construct a Git command anchored to the tick's checkout.
fn command(repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(args);
    command
}

/// Bound the time and output of a Git operation.
fn capture(command: &mut Command, operation: &str) -> Result<Output, String> {
    pg_worker_core::host_command::capture_with_stdout_limit(command, LIMIT, STDOUT_LIMIT)
        .map_err(|error| format!("git {operation}: {error}"))
}

/// The standard output of a Git command that must succeed.
pub(super) fn text(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = run(repo, args)?;
    if !output.status.success() {
        return Err(format!("git {} failed", args[0]));
    }
    String::from_utf8(output.stdout).map_err(|_| format!("git {}: not UTF-8", args[0]))
}

/// Whether merging `second` into `first` without any help gives the tree of `commit`.
pub(super) fn merges_to(
    repo: &Path,
    first: &str,
    second: &str,
    commit: &str,
) -> Result<bool, String> {
    // The computed tree and conflict objects are disposable even during an act tick.
    let scratch =
        tempfile::tempdir().map_err(|error| format!("git merge-tree scratch: {error}"))?;
    let objects = text(
        repo,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
    )?;
    let inherited = std::env::var_os("GIT_ALTERNATE_OBJECT_DIRECTORIES");
    let alternates = std::env::join_paths(
        [PathBuf::from(objects.trim_end_matches('\n'))]
            .into_iter()
            .chain(inherited.iter().flat_map(std::env::split_paths)),
    )
    .map_err(|error| format!("git merge-tree alternates: {error}"))?;
    let merged = capture(
        command(repo, &["merge-tree", "--write-tree", first, second])
            .env("GIT_OBJECT_DIRECTORY", scratch.path())
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", alternates),
        "merge-tree",
    )?;
    match merged.status.code() {
        Some(0) => {}
        // A conflict: somebody resolved it in the commit.
        Some(1) => return Ok(false),
        _ => return Err("git merge-tree failed".into()),
    }
    let tree = text(repo, &["rev-parse", &format!("{commit}^{{tree}}")])?;
    Ok(merged.stdout.split(|byte| *byte == b'\n').next() == Some(tree.trim().as_bytes()))
}

pub(super) fn is_ancestor(repo: &Path, commit: &str, of: &str) -> Result<bool, String> {
    let output = run(repo, &["merge-base", "--is-ancestor", commit, of])?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err("git merge-base failed".into()),
    }
}

/// Whether the commit is in the checkout.
fn present(repo: &Path, commit: &str) -> bool {
    run(repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")])
        .is_ok_and(|output| output.status.success())
}

/// Require the tip GitHub named, fetching main only during an act tick.
pub(crate) fn fetch_main(repo: &Path, tip: &str, act: bool) -> Result<(), String> {
    if act {
        text(repo, &["fetch", "--quiet", "origin", "main"])?;
    }
    if !present(repo, tip) {
        return Err("the tip of main is unavailable in the checkout".into());
    }
    Ok(())
}

/// A file of one commit.
pub(crate) fn blob(repo: &Path, commit: &str, path: &str) -> Result<String, String> {
    text(repo, &["cat-file", "blob", &format!("{commit}:{path}")])
}

/// The commits and paths a head brings onto main.
pub(crate) struct Range {
    pub merge_base: String,
    pub messages: Vec<String>,
    pub paths: Vec<String>,
    /// The time of the oldest commit of the range, by its author and committer dates.
    pub since: Option<i64>,
}

/// Read a pull request's range, fetching a missing head only during an act tick.
pub(crate) fn range(
    repo: &Path,
    number: u64,
    tip: &str,
    head: &str,
    act: bool,
) -> Result<Range, String> {
    if !present(repo, head) {
        if act {
            let reference = format!("pull/{number}/head");
            text(repo, &["fetch", "--quiet", "origin", &reference])?;
        }
        if !present(repo, head) {
            return Err("the head is unavailable in the checkout".into());
        }
    }
    let bases = text(repo, &["merge-base", "--all", tip, head])?;
    let [merge_base] = bases.split_whitespace().collect::<Vec<_>>()[..] else {
        return Err("the head has no single merge base".into());
    };
    let merge_base = merge_base.to_owned();
    let messages = text(
        repo,
        &["log", "-z", "--format=%B", &format!("{merge_base}..{head}")],
    )?
    .split_terminator('\0')
    .map(str::to_owned)
    .collect();
    let paths = pg_worker_core::ci_docs_only::committed_paths(repo, "pull_request", tip, head)?;
    let dates = text(
        repo,
        &["log", "--format=%at %ct", &format!("{merge_base}..{head}")],
    )?;
    let since = dates
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<Vec<i64>, _>>()
        .ok()
        .and_then(|times| times.into_iter().min());
    Ok(Range {
        merge_base,
        messages,
        paths,
        since,
    })
}
