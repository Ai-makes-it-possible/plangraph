//! What the tick reads from the checkout: the tip of main, and the range and paths of one head.
use std::{
    path::Path,
    process::{Command, Output},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(60);
/// The messages of one range can be far longer than the ordinary output of a command.
const STDOUT_LIMIT: usize = 16 << 20;

/// Run Git with the service's own environment, which holds the credentials of a fetch.
fn run(repo: &Path, args: &[&str]) -> Result<Output, String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(args);
    pg_worker_core::host_command::capture_with_stdout_limit(&mut command, LIMIT, STDOUT_LIMIT)
        .map_err(|error| format!("git {}: {error}", args[0]))
}

/// The standard output of a Git command that must succeed.
fn text(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = run(repo, args)?;
    if !output.status.success() {
        return Err(format!("git {} failed", args[0]));
    }
    String::from_utf8(output.stdout).map_err(|_| format!("git {}: not UTF-8", args[0]))
}

/// Whether the commit is in the checkout.
fn present(repo: &Path, commit: &str) -> bool {
    run(repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")])
        .is_ok_and(|output| output.status.success())
}

/// Fetch `main` and require the tip GitHub named, so every later guard can find it.
pub(crate) fn fetch_main(repo: &Path, tip: &str) -> Result<(), String> {
    text(repo, &["fetch", "--quiet", "origin", "main"])?;
    if !present(repo, tip) {
        return Err("the tip of main is not in the fetch".into());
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
}

/// Read the range of pull request `number` from `tip` to `head`, fetching the head when needed.
pub(crate) fn range(repo: &Path, number: u64, tip: &str, head: &str) -> Result<Range, String> {
    if !present(repo, head) {
        let reference = format!("pull/{number}/head");
        text(repo, &["fetch", "--quiet", "origin", &reference])?;
        if !present(repo, head) {
            return Err("the head is not in the fetch".into());
        }
    }
    let merge_base = text(repo, &["merge-base", tip, head])?.trim().to_owned();
    let messages = text(
        repo,
        &["log", "-z", "--format=%B", &format!("{merge_base}..{head}")],
    )?
    .split_terminator('\0')
    .map(str::to_owned)
    .collect();
    let paths = pg_worker_core::ci_docs_only::committed_paths(repo, "pull_request", tip, head)?;
    Ok(Range {
        merge_base,
        messages,
        paths,
    })
}
