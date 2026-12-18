//! Refresh a registered repository's default ref and scope per-repository failures.
use pg_worker_core::{host_command, redact};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

const FAILED: &str = "merged_default_ref_refresh_failed";
const FETCH_LIMIT_SECS: f64 = 20.0;

#[derive(Deserialize)]
pub(super) struct Refresh {
    projects: Vec<String>,
    repo: Option<PathBuf>,
    reference: String,
    git: String,
    timeout: f64,
}

impl Refresh {
    /// Fetch a remote-tracking branch within the Keeper's remaining I/O window.
    pub(super) fn run(self) -> i32 {
        let Some(repo) = self
            .repo
            .as_ref()
            .filter(|path| !path.as_os_str().is_empty())
        else {
            return self.failure(None, "invalid registered repository or ref");
        };
        if !valid_ref(&self.reference) {
            return self.failure(None, "invalid registered repository or ref");
        }
        let Some((remote, branch)) = self.reference.split_once('/') else {
            return 0;
        };
        if !valid_ref(remote) || !valid_ref(branch) {
            return self.failure(None, "invalid registered repository or ref");
        }
        if self.timeout <= 0.0 {
            return self.failure(None, "default-ref fetch deadline elapsed");
        }

        let mut git = Command::new(&self.git);
        git.current_dir(repo)
            .stdin(Stdio::null())
            .args(["fetch", "--quiet", "--", remote])
            .arg(format!(
                "+refs/heads/{branch}:refs/remotes/{}",
                self.reference
            ));
        let limit = Duration::from_secs_f64(self.timeout.min(FETCH_LIMIT_SECS));
        match host_command::capture_with_environment(&mut git, limit) {
            Ok(output) if output.status.success() => 0,
            Ok(output) => self.failure(
                output.status.code(),
                &String::from_utf8_lossy(&output.stderr),
            ),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                self.failure(None, "default-ref fetch timed out")
            }
            Err(error) => self.failure(None, &error.to_string()),
        }
    }

    /// Publish one Keeper journal event for a failed fetch without exposing credentials.
    fn failure(&self, rc: Option<i32>, stderr: &str) -> i32 {
        let stderr: String = redact::redact(stderr.trim()).chars().take(1024).collect();
        let unregistered = self.projects.is_empty().then_some(None);
        for project in self.projects.iter().map(Some).chain(unregistered) {
            eprintln!(
                "{}",
                json!({"event": FAILED, "project": project, "rc": rc, "stderr": stderr})
            );
        }
        1
    }
}

/// Accept the registered-ref grammar before using a ref or remote in Git arguments.
fn valid_ref(reference: &str) -> bool {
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
    /// Retain ordered candidates, omitting failed fetches only for unrelated projects.
    pub(super) fn projects(self) -> Vec<String> {
        self.projects
            .into_iter()
            .filter(|project| {
                project == &self.home
                    || self.scan_errors.get(project).map(String::as_str) != Some(FAILED)
            })
            .collect()
    }
}
