//! A bounded read of the landing owner's acceptance projection.
use super::adapters::{output, output_within, Env};
use serde::Serialize;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// The most one query lists; a list this long may have been cut off.
const OPEN_PULLS_LIMIT: usize = 1000;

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

/// The open pull requests of the checkout's repository that wait for a reviewer or the queue,
/// so without drafts and those labelled `parked`; read under their own cap.
pub(super) fn open_pulls(repo: &Path, env: &Env) -> Result<usize, String> {
    let mut command = Command::new("gh");
    let limit = OPEN_PULLS_LIMIT.to_string();
    command.envs(env).current_dir(repo).args([
        "pr",
        "list",
        "--state",
        "open",
        "--limit",
        &limit,
        "--json",
        "number,isDraft,labels",
    ]);
    let listed = output_within(command, OPEN_PULLS_CAP)?;
    let listed = listed.as_array().ok_or("invalid open pull request list")?;
    if listed.len() >= OPEN_PULLS_LIMIT {
        return Err(format!("{OPEN_PULLS_LIMIT} or more open pull requests"));
    }
    let parked = |pull: &&serde_json::Value| {
        pull["labels"]
            .as_array()
            .is_some_and(|labels| labels.iter().any(|label| label["name"] == "parked"))
    };
    let waiting = listed
        .iter()
        .filter(|pull| pull["isDraft"] != true && !parked(pull));
    Ok(waiting.count())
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

    /// A list as long as the query's limit may be cut off: its length is no count.
    #[cfg(unix)]
    #[test]
    fn a_capped_pull_request_list_is_no_count() {
        let bin = tempfile::tempdir().unwrap();
        let env = Env::from([("PATH".into(), bin.path().display().to_string())]);
        for (length, counted) in [(999, true), (1000, false)] {
            let rows = vec!["0"; length].join(",");
            pg_worker_core::executable_test_support::write_private_executable(
                bin.path().join("gh"),
                format!("#!/bin/sh\nprintf '[{rows}]'\n"),
            );
            let open = open_pulls(bin.path(), &env);
            assert_eq!(open.is_ok(), counted, "{length}: {open:?}");
        }
    }

    /// Drafts and parked pull requests wait for nobody, so they fill no place.
    #[cfg(unix)]
    #[test]
    fn drafts_and_parked_pull_requests_are_not_counted() {
        let bin = tempfile::tempdir().unwrap();
        let env = Env::from([("PATH".into(), bin.path().display().to_string())]);
        let row = |draft: bool, label: &str| serde_json::json!({"number":1,"isDraft":draft,"labels":[{"name":label}]});
        let mut rows = vec![row(false, "parked-later"); 7];
        rows.extend([
            row(true, "ready"),
            row(false, "parked"),
            row(true, "parked"),
        ]);
        let listed = serde_json::Value::Array(rows);
        pg_worker_core::executable_test_support::write_private_executable(
            bin.path().join("gh"),
            format!(
                "#!/bin/sh\ncase \"$*\" in *number,isDraft,labels*) ;; *) exit 1 ;; esac\nprintf '%s' '{listed}'\n"
            ),
        );
        assert_eq!(open_pulls(bin.path(), &env), Ok(7));
    }
}
