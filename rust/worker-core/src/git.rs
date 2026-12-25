//! Thin wrapper over the `git` CLI.

use std::{path::Path, process::Command, time::Duration};

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("io error running git: {0}")]
    Io(#[from] std::io::Error),
    #[error("git {args} failed (exit {code:?}): {stderr}")]
    Failed {
        args: String,
        code: Option<i32>,
        stderr: String,
    },
    #[error(
        "refusing revision {0:?}: empty, option-like or containing whitespace/control characters"
    )]
    BadRev(String),
}

/// Reject a caller-supplied revision that git could parse as an option
/// (leading `-`) or that is not a single token, before it reaches an argv.
pub fn check_rev(rev: &str) -> Result<(), GitError> {
    if rev.is_empty()
        || rev.starts_with('-')
        || rev.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(GitError::BadRev(rev.to_string()));
    }
    Ok(())
}

/// Run `git <args>` in `dir` and return raw stdout bytes.
pub fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    read_bytes(&mut command(dir), args)
}

/// [`git_bytes`] with every inherited `GIT_*` variable removed.
pub fn git_bytes_isolated(dir: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    let mut cmd = command(dir);
    crate::host_command::isolate_git(&mut cmd);
    read_bytes(&mut cmd, args)
}

/// Prepare Git with the same prompt and fixture settings for every read.
fn command(dir: &Path) -> Command {
    #[cfg(test)]
    let mut cmd = crate::git_test_support::command(dir);
    #[cfg(not(test))]
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null());
    cmd
}

/// Capture a Git read while preserving its diagnostic and literal stdout bytes.
fn read_bytes(cmd: &mut Command, args: &[&str]) -> Result<Vec<u8>, GitError> {
    let out = cmd.args(args).output()?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(GitError::Failed {
            args: args.join(" "),
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

/// The repository-local environment that must not cross a worktree boundary.
pub struct LocalEnv(Vec<String>);

impl LocalEnv {
    /// Let Git report its own list of local overrides.
    pub fn discover(dir: &Path) -> Result<Self, GitError> {
        Ok(Self(
            git(dir, &["rev-parse", "--local-env-vars"])?
                .lines()
                .map(str::to_owned)
                .collect(),
        ))
    }

    /// Select the checkout by its directory and read the literal objects there.
    pub fn scrub(&self, cmd: &mut Command) {
        for variable in &self.0 {
            cmd.env_remove(variable);
        }
        cmd.env("GIT_NO_REPLACE_OBJECTS", "1");
    }

    /// Capture Git bytes without caller-provided repository, worktree or index overrides.
    pub fn read_bytes(&self, dir: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
        let mut cmd = command(dir);
        self.scrub(&mut cmd);
        read_bytes(&mut cmd, args)
    }

    /// Read Git text under the same checkout environment as an isolated child process.
    pub fn read(&self, dir: &Path, args: &[&str]) -> Result<String, GitError> {
        Ok(String::from_utf8_lossy(&self.read_bytes(dir, args)?)
            .trim()
            .to_owned())
    }
}

/// Run `git <args>` in `dir` with `env` set last (so it wins over any ambient or fixture value).
pub fn git_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String, GitError> {
    #[cfg(test)]
    let mut cmd = crate::git_test_support::command(dir);
    #[cfg(not(test))]
    let mut cmd = Command::new("git");
    let out = cmd
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(env.iter().copied())
        .stdin(std::process::Stdio::null())
        .output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(GitError::Failed {
            args: args.join(" "),
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

/// Run `git <args>` in `dir` with `input` on stdin and return trimmed stdout (for `mktree` and `hash-object`).
pub fn git_stdin(dir: &Path, args: &[&str], input: &str) -> Result<String, GitError> {
    #[cfg(test)]
    let mut cmd = crate::git_test_support::command(dir);
    #[cfg(not(test))]
    let mut cmd = Command::new("git");
    let mut child = cmd
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        std::io::Write::write_all(&mut stdin, input.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(GitError::Failed {
            args: args.join(" "),
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

/// Run `git <args>` in `dir` and return trimmed stdout as a string.
pub fn git(dir: &Path, args: &[&str]) -> Result<String, GitError> {
    let b = git_bytes(dir, args)?;
    Ok(String::from_utf8_lossy(&b).trim().to_string())
}

/// Check whether the head merges cleanly into the pinned origin commit within the deadline.
pub fn merges_cleanly(repo: &Path, origin: &str, head: &str, timeout: Duration) -> bool {
    if !matches!(origin.len(), 40 | 64)
        || !origin
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || check_rev(head).is_err()
    {
        return false;
    }
    crate::host_command::capture(
        command(repo).args(["merge-tree", "--write-tree", "--no-messages", origin, head]),
        timeout,
    )
    .is_ok_and(|output| output.status.success())
}

/// Check the pinned pair using the time limit supplied by the admission command.
pub fn merge_probe(repo: &Path, origin: &str, head: &str, seconds: &str) -> bool {
    let timeout = seconds
        .parse::<f64>()
        .ok()
        .filter(|seconds| *seconds <= f64::from(u32::MAX))
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
    timeout.is_some_and(|timeout| merges_cleanly(repo, origin, head, timeout))
}
