//! Registry object availability; no writer or publication policy.
use crate::{hosts::RepoEntry, lockfile};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error("invalid_workspace")]
    Invalid(&'static str),
    #[error("io")]
    Io(#[from] std::io::Error),
    #[error("git_failed")]
    Git,
    #[error("fetch_lock")]
    Lock,
    #[error("sha_not_reachable")]
    ShaNotReachable,
    #[error("bundle_too_large")]
    BundleTooLarge,
    #[error("workspace_verify")]
    Verify(&'static str),
}

/// Recognize the branch namespace and identifier written by the placement transport.
pub fn is_placement_branch(reference: &str) -> bool {
    reference
        .strip_prefix("refs/heads/plangraph-placement/")
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Run repository Git from the supplied root without inherited Git controls.
pub fn git_command(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    #[cfg(test)]
    {
        crate::git_test_support::set_fixture_home(&mut cmd, root);
        cmd.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join("absent-config"));
    }
    cmd
}

/// Check the full SHA-1 object names used by the writer and prompt records.
pub(crate) fn is_hex_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Resolve a commit within both the Git probe limit and the caller's work cutoff.
pub(crate) fn resolve_commit_sha_before(
    repo: &Path,
    rev: &str,
    work: Option<Instant>,
) -> io::Result<String> {
    let rev = rev.trim();
    if rev.is_empty() {
        return Err(io::Error::other("missing revision"));
    }
    let out = crate::host_command::output_before(
        git_command(repo).args([
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ]),
        Duration::from_secs(5),
        work,
    )?;
    let sha = std::str::from_utf8(&out)
        .map_err(io::Error::other)?
        .trim()
        .to_ascii_lowercase();
    is_hex_sha(&sha)
        .then_some(sha)
        .ok_or_else(|| io::Error::other("invalid commit SHA"))
}

/// Capture Git stdout without a pipe reader that could outlive a timed-out child.
pub fn git_output_until(
    command: &mut Command,
    deadline: Instant,
    cap: usize,
) -> Result<(ExitStatus, Vec<u8>), ResolveError> {
    git_output_until_with(command, deadline, cap, &crate::stall::status_until)
}

type BoundedStatus<'a> = &'a dyn Fn(&mut Command, Instant) -> std::io::Result<ExitStatus>;

fn git_output_until_with(
    command: &mut Command,
    deadline: Instant,
    cap: usize,
    status: BoundedStatus<'_>,
) -> Result<(ExitStatus, Vec<u8>), ResolveError> {
    let mut output = tempfile::tempfile()?;
    command.stdout(output.try_clone()?).stderr(Stdio::null());
    let status = status(command, deadline)?;
    output.rewind()?;
    let mut bytes = Vec::new();
    output
        .take(cap.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > cap {
        return Err(ResolveError::Git);
    }
    Ok((status, bytes))
}

struct Git<'a> {
    root: &'a Path,
    deadline: Option<(Instant, BoundedStatus<'a>)>,
}

impl Git<'_> {
    fn run(
        &self,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<(ExitStatus, Vec<u8>), ResolveError> {
        let mut command = git_command(self.root);
        command.args(args).stderr(Stdio::null());
        if let Some(bytes) = input {
            let mut file = tempfile::tempfile()?;
            file.write_all(bytes)?;
            file.rewind()?;
            command.stdin(file);
        }
        if let Some((deadline, status)) = self.deadline {
            git_output_until_with(&mut command, deadline, 1024 * 1024, status)
        } else {
            let out = command.output()?;
            Ok((out.status, out.stdout))
        }
    }

    fn output(&self, args: &[&str]) -> Result<Vec<u8>, ResolveError> {
        let (status, stdout) = self.run(args, None)?;
        if !status.success() {
            return Err(ResolveError::Git);
        }
        Ok(stdout)
    }

    fn common_dir(&self) -> Result<PathBuf, ResolveError> {
        let bytes = self.output(&["rev-parse", "--git-common-dir"])?;
        let text = std::str::from_utf8(&bytes).map_err(|_| ResolveError::Git)?;
        Ok(self
            .root
            .join(text.trim_end_matches(['\r', '\n']))
            .canonicalize()?)
    }

    fn has_commit(&self, sha: &str) -> Result<bool, ResolveError> {
        let revision = format!("{sha}^{{commit}}");
        let (status, _) = self.run(&["cat-file", "-e", &revision], None)?;
        if status.success() {
            return Ok(true);
        }
        // A failed peel is a reachability miss for missing or non-commit objects.
        let query = format!("{sha}\n");
        let (status, stdout) = self.run(&["cat-file", "--batch-check"], Some(query.as_bytes()))?;
        let response = String::from_utf8_lossy(&stdout);
        let fields: Vec<_> = response.split_whitespace().collect();
        let non_commit = matches!(fields.as_slice(), [oid, "blob" | "tree" | "tag", size]
            if *oid == sha && size.parse::<u64>().is_ok());
        if status.success() && (stdout == format!("{sha} missing\n").as_bytes() || non_commit) {
            Ok(false)
        } else {
            Err(ResolveError::Git)
        }
    }
}

/// Ensure a commit exists locally, fetching only the registry origin on a miss.
pub fn ensure_commit(repo: &RepoEntry, sha: &str, wait: Duration) -> Result<(), ResolveError> {
    ensure_commit_inner(repo, sha, wait, None)
}

/// Ensure a commit exists within a shared deadline for lock waits and Git subprocesses.
pub fn ensure_commit_until(
    repo: &RepoEntry,
    sha: &str,
    wait: Duration,
    deadline: Instant,
) -> Result<(), ResolveError> {
    ensure_commit_until_with(repo, sha, wait, deadline, &crate::stall::status_until)
}

/// Use the normal locked commit lookup with a supplied bounded Git status runner.
pub fn ensure_commit_until_with(
    repo: &RepoEntry,
    sha: &str,
    wait: Duration,
    deadline: Instant,
    status: BoundedStatus<'_>,
) -> Result<(), ResolveError> {
    ensure_commit_inner(repo, sha, wait, Some((deadline, status)))
}

fn ensure_commit_inner(
    repo: &RepoEntry,
    sha: &str,
    wait: Duration,
    deadline: Option<(Instant, BoundedStatus<'_>)>,
) -> Result<(), ResolveError> {
    if sha.len() != 40
        || !sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ResolveError::Invalid("sha"));
    }
    let git = Git {
        root: Path::new(&repo.root),
        deadline,
    };
    if git.has_commit(sha)? {
        return Ok(());
    }
    let common = git.common_dir()?;
    let wait = deadline.map_or(wait, |(end, _)| {
        wait.min(end.saturating_duration_since(Instant::now()))
    });
    let _guard =
        lockfile::lock_with_retry(&common.join("spawner-fetch.lock"), wait, &mut rand::rng())
            .map_err(|_| ResolveError::Lock)?;
    if git.common_dir()? != common {
        return Err(ResolveError::Verify("common_dir"));
    }
    if git.has_commit(sha)? {
        return Ok(());
    }
    let remote = git.output(&["remote", "get-url", "--all", "origin"])?;
    let remote = std::str::from_utf8(&remote).map_err(|_| ResolveError::Git)?;
    if remote.trim_end_matches(['\r', '\n']) != repo.remote {
        return Err(ResolveError::Verify("remote"));
    }
    git.output(&["fetch", "--", "origin"])?;
    if git.has_commit(sha)? {
        Ok(())
    } else {
        Err(ResolveError::ShaNotReachable)
    }
}

#[cfg(test)]
#[path = "workspace_resolver_tests.rs"]
mod tests;
