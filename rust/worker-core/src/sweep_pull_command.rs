//! Bounded GitHub CLI queries with actionable diagnostics safe for a cleanup receipt.

use crate::host_command;
use std::{env, io, path::Path, process::Command, time::Duration};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct PullLookupFailure(pub(crate) &'static str);

/// Try PATH first, then the user's standard binary directory when the service cannot find gh.
pub(super) fn query(repo: &Path, args: &[&str]) -> io::Result<String> {
    let run = |program: &Path| {
        host_command::capture(
            Command::new(program)
                .current_dir(repo)
                .args(args)
                .env("GH_PROMPT_DISABLED", "1"),
            Duration::from_secs(30),
        )
    };
    let output = run(Path::new("gh"))
        .or_else(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                if let Some(home) = env::var_os("HOME").filter(|home| Path::new(home).is_absolute())
                {
                    return run(&Path::new(&home).join(".local/bin/gh"));
                }
            }
            Err(error)
        })
        .map_err(|error| {
            let reason = match error.kind() {
                io::ErrorKind::NotFound => "gh executable missing from PATH and ~/.local/bin",
                io::ErrorKind::PermissionDenied => "gh executable is inaccessible",
                io::ErrorKind::TimedOut => "gh PR query timed out",
                _ => "gh PR query could not be run",
            };
            io::Error::new(error.kind(), PullLookupFailure(reason))
        })?;
    if output.status.success() {
        return String::from_utf8(output.stdout).map_err(|_| {
            io::Error::other(PullLookupFailure("gh returned an invalid PR inventory"))
        });
    }
    // The CLI can include URLs or account details on stderr. Keep only the failure class.
    let diagnostic = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
    let reason = if diagnostic.contains("rate limit") || diagnostic.contains("http 429") {
        "GitHub API rate limit reached"
    } else if output.status.code() == Some(4)
        || [
            "gh auth login",
            "gh_token environment variable",
            "http 401",
            "bad credentials",
        ]
        .iter()
        .any(|message| diagnostic.contains(message))
    {
        "gh is not logged in or its credentials were rejected"
    } else {
        "gh PR query failed"
    };
    Err(io::Error::other(PullLookupFailure(reason)))
}
