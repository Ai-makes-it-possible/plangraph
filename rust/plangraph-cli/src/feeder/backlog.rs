//! A bounded read of the landing owner's acceptance projection.
use super::adapters::{output, output_within, Env};
use serde::Serialize;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// A stalled forge must leave the tick the time to take the started items.
const OPEN_PULLS_CAP: Duration = Duration::from_secs(10);

#[derive(Debug, Default, Serialize)]
pub(super) struct Backlog {
    pub limit: Option<usize>,
    pub pending: Option<usize>,
    pub refusal: Option<String>,
}

/// Read the current backlog only when the feeder policy sets a limit.
pub(super) fn sample(repo: &Path, env: &Env, max: Option<usize>) -> Backlog {
    let Some(limit) = max else {
        return Backlog::default();
    };
    let count = || {
        let binary = std::env::current_exe().map_err(|_| "current executable unavailable")?;
        let mut command = Command::new(binary);
        command
            .envs(env)
            .args(["land-train", "waiting", "--repo"])
            .arg(repo)
            .args(["--format", "count"]);
        for (setting, flag) in [
            ("PG_LAND_ACCEPT_DIR", "--accept-dir"),
            ("PG_LAND_SINGLE_SEAT", "--single-seat"),
        ] {
            if let Some(value) = env.get(setting) {
                command.arg(flag).arg(value);
            }
        }
        let response = output(command)?;
        response
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| "invalid landing backlog count".into())
    };
    project(limit, count())
}

/// Keep the observed count and include an admission reason when the guard blocks.
pub(super) fn project(limit: usize, count: Result<usize, String>) -> Backlog {
    match count {
        Ok(pending) => Backlog {
            limit: Some(limit),
            pending: Some(pending),
            refusal: (pending > limit).then(|| format!("landing_backlog:{pending}/{limit}")),
        },
        Err(error) => Backlog {
            limit: Some(limit),
            pending: None,
            refusal: Some(format!("landing_backlog_unavailable: {error}")),
        },
    }
}

/// How the tick counts open pull requests; tests inject a count.
pub(super) type OpenPulls = fn(&Path, &Env) -> Result<usize, String>;

/// The open pull requests of the checkout's repository, read under their own cap.
pub(super) fn open_pulls(repo: &Path, env: &Env) -> Result<usize, String> {
    let mut command = Command::new("gh");
    command.envs(env).current_dir(repo).args([
        "pr", "list", "--state", "open", "--limit", "1000", "--json", "number",
    ]);
    output_within(command, OPEN_PULLS_CAP)?
        .as_array()
        .map(Vec::len)
        .ok_or_else(|| "invalid open pull request list".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boundary is inclusive and missing evidence stops admission.
    #[test]
    fn backlog_refusals_include_the_actual_count_or_source_error() {
        assert!(project(3, Ok(3)).refusal.is_none());
        assert_eq!(
            project(3, Ok(4)).refusal.as_deref(),
            Some("landing_backlog:4/3")
        );
        assert_eq!(
            project(3, Err("source unavailable".into()))
                .refusal
                .as_deref(),
            Some("landing_backlog_unavailable: source unavailable")
        );
    }
}
