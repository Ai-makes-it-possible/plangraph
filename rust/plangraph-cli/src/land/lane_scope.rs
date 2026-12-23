//! Which remote branches may go, over all of `refs/heads/*`: protected and evidence names never,
//! `lane/*` by the classes of `lane_proof`, every branch once its tip is inside main or its merged
//! pull request still ends at that tip. Any doubt keeps the branch and names the reason.
use super::lane_proof::{age_secs, classify, inside, present, Class, Replacement};
use crate::site::config::LaneCleanup;
use pg_worker_core::{host_command, lane_delete};
use serde::Deserialize;
use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// A head inside main may still be in use this long after its last commit.
const YOUNG_SECS: u64 = 72 * 3600;

/// One pull request of this repository's own branches.
#[derive(Deserialize)]
pub(super) struct Pull {
    number: u64,
    state: String,
    #[serde(rename = "baseRefName")]
    base: String,
    #[serde(rename = "headRefName")]
    name: String,
    #[serde(rename = "headRefOid")]
    head: String,
    #[serde(rename = "isCrossRepository")]
    fork: bool,
}

/// Every pull request by head branch name; an error when the list could not be read whole.
pub(super) type History = Result<BTreeMap<String, Vec<Pull>>, String>;

const HISTORY_BYTES: usize = 64 * 1024 * 1024;

/// The class of one branch, and why it goes (`Ok`) or stays (`Err`).
pub(super) struct Judgement {
    pub class: Class,
    pub verdict: Result<String, String>,
}

fn keep(class: Class, why: impl Into<String>) -> Judgement {
    Judgement {
        class,
        verdict: Err(why.into()),
    }
}

fn gone(class: Class, why: impl Into<String>) -> Judgement {
    Judgement {
        class,
        verdict: Ok(why.into()),
    }
}

/// One paged read for the whole run: a call per branch would use up the shared API quota.
fn read_history(repo: &Path, target: &str) -> History {
    // `gh` pages to the end; it needs a number, and this one is no ceiling a repository reaches.
    let limit = i32::MAX.to_string();
    let mut command = Command::new("gh");
    command.current_dir(repo).args([
        "pr",
        "list",
        "--repo",
        target,
        "--state",
        "all",
        "--limit",
        &limit,
        "--json",
        "number,state,baseRefName,headRefName,headRefOid,isCrossRepository",
    ]);
    let unavailable = |why: String| format!("pull request history unavailable: {why}");
    let out = host_command::capture_with_stdout_limit(
        &mut command,
        Duration::from_secs(600),
        HISTORY_BYTES,
    )
    .map_err(|e| unavailable(e.to_string()))?;
    if !out.status.success() {
        return Err(unavailable("gh failed".into()));
    }
    let pulls: Vec<Pull> =
        serde_json::from_slice(&out.stdout).map_err(|e| unavailable(e.to_string()))?;
    let mut by_name = BTreeMap::<String, Vec<Pull>>::new();
    for pull in pulls.into_iter().filter(|p| !p.fork) {
        by_name.entry(pull.name.clone()).or_default().push(pull);
    }
    Ok(by_name)
}

/// The merged pull request into main that still ends at `sha`.
fn merged_at<'a>(pulls: &'a [Pull], sha: &str) -> Option<&'a Pull> {
    pulls
        .iter()
        .find(|p| p.state == "MERGED" && p.base == "main" && p.head == sha)
}

pub(super) struct Scope<'a> {
    pub repo: &'a Path,
    pub gh_target: String,
    pub main: String,
    pub stale_days: u64,
    /// The remote heads read in this run.
    pub heads: &'a [(String, String)],
    pub records: &'a [Replacement],
    pub site: &'a LaneCleanup,
    /// Read on first need.
    pub history: OnceCell<History>,
}

impl Scope<'_> {
    pub fn judge(&self, reference: &str, sha: &str) -> Judgement {
        let name = reference
            .strip_prefix(lane_delete::BRANCH_PREFIX)
            .unwrap_or(reference);
        if lane_delete::never_deleted(name) || self.site.protects(name) {
            return keep(Class::Protected, "protected-name");
        }
        if lane_delete::is_evidence(name) {
            return keep(Class::Evidence, "evidence branch");
        }
        let judged = if lane_delete::is_lane_ref(reference) {
            self.lane(reference, name, sha)
        } else {
            self.other(name, sha)
        };
        judged.unwrap_or_else(|why| keep(Class::Unproven, why))
    }

    /// The pull requests that had `name` as head.
    fn history(&self, name: &str) -> Result<&[Pull], String> {
        self.history
            .get_or_init(|| read_history(self.repo, &self.gh_target))
            .as_ref()
            .map(|all| all.get(name).map_or(&[][..], Vec::as_slice))
            .map_err(Clone::clone)
    }

    fn pr_merged(&self, pulls: &[Pull], sha: &str) -> Option<Judgement> {
        merged_at(pulls, sha).map(|p| {
            gone(
                Class::PrMerged,
                format!("pull request #{} merged at this tip", p.number),
            )
        })
    }

    fn lane(&self, reference: &str, name: &str, sha: &str) -> Result<Judgement, String> {
        let class = classify(
            self.repo,
            &self.main,
            self.stale_days,
            self.heads,
            reference,
            sha,
            self.records,
        )?;
        Ok(match class {
            Class::Merged => gone(class, "tip is inside main"),
            Class::InMain => gone(class, "merging it changes nothing"),
            Class::Superseded(_) => gone(class, "a recorded replacement keeps its work"),
            _ => match self.history(name) {
                Ok(pulls) => self
                    .pr_merged(pulls, sha)
                    .unwrap_or_else(|| keep(class, "no record that it is finished")),
                Err(why) => keep(class, why),
            },
        })
    }

    /// Outside `lane/*`: a head inside main goes once it is 72 hours old; anything younger or
    /// outside main goes only when a merged pull request into main ends at exactly this commit.
    fn other(&self, name: &str, sha: &str) -> Result<Judgement, String> {
        present(self.repo, sha)?;
        let young = age_secs(self.repo, sha)? < YOUNG_SECS;
        let inside = inside(self.repo, sha, &self.main)?;
        if inside && !young {
            return Ok(gone(Class::Merged, "tip is inside main"));
        }
        let class = if inside {
            Class::Merged
        } else {
            Class::Unmerged
        };
        let pulls = match self.history(name) {
            Ok(pulls) => pulls,
            Err(why) => return Ok(keep(class, why)),
        };
        Ok(self.pr_merged(pulls, sha).unwrap_or_else(|| {
            keep(
                class,
                if young {
                    "younger than 72 hours and no pull request into main merged at this tip"
                } else {
                    "no pull request into main merged at this tip"
                },
            )
        }))
    }
}
