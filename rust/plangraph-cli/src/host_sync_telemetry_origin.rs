//! Resolve the checkout repository without writing to its remote configuration.
use crate::keeper_policy::merged_pr_batch::resolve_repository;
use std::{io, path::Path};

/// Locate the configured checkout repository through its origin.
fn origin(checkout: &Path) -> io::Result<(String, bool)> {
    let mut git = std::process::Command::new("git");
    pg_worker_core::host_command::isolate_git(&mut git);
    git.current_dir(checkout)
        .args(["remote", "get-url", "origin"]);
    pg_worker_core::host_command::output(&mut git, std::time::Duration::from_secs(2))
        .and_then(|remote| {
            let remote = String::from_utf8_lossy(&remote);
            let url = remote.trim();
            let slug = crate::ci_watch::github::repository(url).map_err(io::Error::other)?;
            let local = std::path::Path::new(url).is_absolute();
            Ok((slug, local))
        })
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("cannot read origin in {}: {error}", checkout.display()),
            )
        })
}

/// Resolve the configured checkout's origin using the forge's repository identity.
pub(in crate::host_sync) fn current_repository(
    checkout: &Path,
) -> Result<(String, String), &'static str> {
    let (origin, _) = origin(checkout).map_err(|_| "checkout-origin-unavailable")?;
    let repo = resolve(&origin)?;
    Ok((origin, repo))
}

/// A new environment can be initialized from a local clone without a forge binding.
pub(in crate::host_sync) fn initial_repository(checkout: &Path) -> io::Result<String> {
    let (origin, local) = origin(checkout)?;
    if local {
        Ok(origin)
    } else {
        resolve(&origin).map_err(|status| io::Error::other(format!("{} {status}", super::REPO)))
    }
}

/// Keep the reason bounded and independent of forge output or credentials.
pub(super) fn resolve(origin: &str) -> Result<String, &'static str> {
    resolve_repository(Path::new("gh"), origin).map_err(|reason| match reason {
        "access" => "not-checked-forge-access",
        "time_limit" => "not-checked-forge-time-limit",
        _ => "not-checked-forge-bad-answer",
    })
}
