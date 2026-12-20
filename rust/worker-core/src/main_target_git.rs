//! Bounded Git evidence for Cargo target cleanup and the automatic reaper.
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

/// Limit each Git query by the remaining cleanup window and its operation cap.
fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .map(|time| time.min(Duration::from_secs(30)))
        .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
}

/// Run a bounded Git probe and refuse unsuccessful status.
pub(crate) fn git_until(tree: &Path, args: &[&str], deadline: Instant) -> io::Result<Vec<u8>> {
    let command = args
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing Git subcommand"))?;
    let output = crate::host_command::capture_with_stdin(
        crate::workspace_resolver::git_command(tree).args(args),
        Instant::now() + remaining(deadline)?,
    )?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "git {command}: {}",
            output.status
        )));
    }
    Ok(output.stdout)
}

/// Check that the standard worktree Cargo target contains only ignored, untracked files.
pub fn ignored_rust_target(tree: &Path, deadline: Instant) -> io::Result<bool> {
    ignored_target(tree, "rust/target", deadline)
}

/// Check the ignore boundary and the contents of the requested in-checkout target.
pub(crate) fn ignored_target(tree: &Path, relative: &str, deadline: Instant) -> io::Result<bool> {
    let git = |args: &[&str]| git_until(tree, args, deadline);
    let relative = format!("{relative}/");
    let ignored = git(&[
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
        "--",
        &relative,
    ])?;
    Ok(ignored == format!("{relative}\0").as_bytes()
        && git(&[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            &relative,
        ])?
        .is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty invocation returns an input error instead of panicking.
    #[test]
    fn git_until_rejects_empty_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let error =
            git_until(temp.path(), &[], Instant::now() + Duration::from_secs(5)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}
