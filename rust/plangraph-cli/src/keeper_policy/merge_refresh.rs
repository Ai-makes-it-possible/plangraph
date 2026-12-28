//! Refresh a registered repository's default ref and scope per-repository failures.
use pg_worker_core::{host_command, redact};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(super) const FAILED: &str = "merged_default_ref_refresh_failed";
pub(super) const INDEX_DEADLINE: &str = "merge_index_budget_exceeded";
/// The default branch of a repository moved past the commit that was indexed.
pub(super) const TIP_CHANGED: &str = "merge_index_tip_changed";
const MAX_FETCH_BUDGET: Duration = Duration::from_secs(20);

#[derive(Deserialize)]
pub(super) struct Refresh {
    projects: Vec<String>,
    repo: Option<PathBuf>,
    reference: String,
    git: String,
    // The adapter samples the caller's scan or request deadline at dispatch.
    #[serde(rename = "timeout")]
    scan_remaining: f64,
}

impl Refresh {
    /// Refresh the default branch and the origin heads used by merge-close lane checks.
    pub(super) fn run(self) -> i32 {
        let started = Instant::now();
        let Some(repo) = self
            .repo
            .as_ref()
            .filter(|path| !path.as_os_str().is_empty())
        else {
            return self.report(None, "invalid registered repository or ref", started, None);
        };
        if !valid_ref(&self.reference) {
            return self.report(None, "invalid registered repository or ref", started, None);
        }
        let Some((remote, branch)) = self.reference.split_once('/') else {
            return 0;
        };
        if !valid_ref(remote) || !valid_ref(branch) {
            return self.report(None, "invalid registered repository or ref", started, None);
        }
        let deadline = started + self.fetch_budget();
        if Instant::now() >= deadline {
            return self.report(None, "default-ref fetch deadline elapsed", started, None);
        }

        let mut git = Command::new(&self.git);
        git.current_dir(repo)
            .stdin(Stdio::null())
            .args(["fetch", "--quiet"]);
        if remote == "origin" {
            // Scope pruning to the explicit origin refspecs even with custom fetch mappings.
            git.args(["--prune", "--no-prune-tags", "--refmap="]);
        }
        git.args(["--", remote]).arg(format!(
            "+refs/heads/{branch}:refs/remotes/{}",
            self.reference
        ));
        if remote == "origin" {
            git.arg("+refs/heads/*:refs/remotes/origin/*");
        }
        let git_started = Instant::now();
        let (rc, stderr) = match host_command::capture_with_environment_until(&mut git, deadline) {
            Ok(output) => (
                output.status.code(),
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                (None, "default-ref fetch timed out".into())
            }
            Err(error) => (None, error.to_string()),
        };
        self.report(rc, &stderr, started, Some(git_started))
    }

    /// Clamp the sampled allowance to the default-ref operation's own ceiling.
    fn fetch_budget(&self) -> Duration {
        Duration::from_secs_f64(
            self.scan_remaining
                .clamp(0.0, MAX_FETCH_BUDGET.as_secs_f64()),
        )
    }

    /// Record setup and Git wall time separately alongside the remaining scan budget.
    fn report(
        &self,
        rc: Option<i32>,
        stderr: &str,
        started: Instant,
        git_started: Option<Instant>,
    ) -> i32 {
        let ended = Instant::now();
        let success = rc == Some(0);
        let event = if success {
            "merged_default_ref_refreshed"
        } else {
            FAILED
        };
        let stderr: String = if success {
            String::new()
        } else {
            redact::redact(stderr.trim()).chars().take(1024).collect()
        };
        let unregistered = self.projects.is_empty().then_some(None);
        for project in self.projects.iter().map(Some).chain(unregistered) {
            eprintln!(
                "{}",
                json!({
                    "event": event,
                    "project": project,
                    "rc": rc,
                    "stderr": stderr,
                    "fetch_pid": std::process::id(),
                    "scan_remaining_ms": (self.scan_remaining * 1_000.0) as u64,
                    "fetch_budget_ms": self.fetch_budget().as_millis(),
                    "setup_ms": git_started.unwrap_or(ended).duration_since(started).as_millis(),
                    "git_ms": git_started.map_or(0, |start| ended.duration_since(start).as_millis()),
                    "elapsed_ms": ended.duration_since(started).as_millis(),
                })
            );
        }
        i32::from(!success)
    }
}

/// Prioritize the Keeper's own repository while preserving selection and peer scan order.
pub(super) fn order_projects(mut projects: Vec<String>) -> Vec<String> {
    projects.sort_by_key(|project| project != "plangraph");
    projects
}

/// Accept the registered-ref grammar before using a ref or remote in Git arguments.
pub(super) fn valid_ref(reference: &str) -> bool {
    !reference.is_empty()
        && !reference.starts_with('-')
        && !reference.contains("..")
        && reference
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._/-".contains(&byte))
}

#[derive(Deserialize)]
pub(super) struct CloseScan {
    home: String,
    projects: Vec<String>,
    scan_errors: BTreeMap<String, String>,
}

impl CloseScan {
    /// Retain the item's own project even if its default ref or index deadline failed.
    pub(super) fn projects(self) -> Vec<String> {
        self.projects
            .into_iter()
            .filter(|project| {
                project == &self.home
                    || !matches!(
                        self.scan_errors.get(project).map(String::as_str),
                        Some(FAILED | INDEX_DEADLINE)
                    )
            })
            .collect()
    }
}
