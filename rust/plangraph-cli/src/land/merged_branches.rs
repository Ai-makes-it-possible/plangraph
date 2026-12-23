//! The remote branches outside `lane/*` that `lane-cleanup --merged-branches` may retire: each
//! needs a merged pull request at its exact head, and its work must be on main.
use pg_worker_core::{host_command, lane_delete};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// Merged pull requests as (full branch ref, head). A branch the answer does not name stays.
pub(super) struct Merged(BTreeSet<(String, String)>);

#[derive(serde::Deserialize)]
struct Pull {
    #[serde(rename = "headRefName")]
    head: String,
    #[serde(rename = "headRefOid")]
    sha: String,
    #[serde(rename = "isCrossRepository")]
    cross_repository: bool,
}

impl Merged {
    pub fn read(repo: &Path, gh_target: &str) -> Result<Self, String> {
        let mut command = Command::new("gh");
        command.current_dir(repo).args([
            "pr", "list", "--state", "merged", "--limit", "10000", "--repo", gh_target,
        ]);
        command.args(["--json", "headRefName,headRefOid,isCrossRepository"]);
        let text = host_command::output(&mut command, Duration::from_secs(300))
            .map_err(|e| format!("merged pull requests unreadable: {e}"))?;
        let rows: Vec<Pull> = serde_json::from_slice(&text)
            .map_err(|e| format!("merged pull requests unreadable: {e}"))?;
        Ok(Self(
            // A fork's branch of the same name is not this repository's branch.
            rows.into_iter()
                .filter(|p| !p.cross_repository)
                .map(|p| (format!("refs/heads/{}", p.head), p.sha))
                .collect(),
        ))
    }

    /// Why a head outside `lane/*` stays before any git proof is read.
    pub fn keeps(&self, reference: &str, sha: &str) -> Option<&'static str> {
        if !lane_delete::is_work_branch(reference) {
            Some("protected-name")
        } else if !self.0.contains(&(reference.into(), sha.into())) {
            Some("no-merged-pull-request-at-this-head")
        } else {
            None
        }
    }
}
