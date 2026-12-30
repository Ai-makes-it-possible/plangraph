//! Verify GitHub PR associations by commit in bounded repository batches.
use super::refresh_observations::item_id;
use crate::ci_watch::github::same_repository;
use pg_worker_core::host_command::{capture, capture_with_environment_until};
use pg_worker_core::resource_history::harness::branch_tag;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    io::{Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const QUERY_LIMIT: usize = 200;

#[derive(Deserialize)]
pub(super) struct Request {
    project: String,
    target_ref: Option<String>,
    adapter: String,
    #[serde(default)]
    adapter_fields: BTreeSet<String>,
    mode: Option<String>,
    gh: Option<PathBuf>,
    git: Option<PathBuf>,
    commits: BTreeMap<String, Vec<Value>>,
    keys: Vec<String>,
    #[serde(default)]
    cached: Vec<([String; 2], (Value, f64))>,
    now: Option<f64>,
    miss_seconds: Option<f64>,
    timeout_seconds: Option<f64>,
    enabled: Option<bool>,
}

impl Request {
    /// Return authoritative matching records, omitting unavailable or incomplete answers.
    pub(super) fn read(self) -> Value {
        let mut observations = BTreeMap::new();
        let mut requests = 0;
        if self.enabled != Some(false)
            && self.adapter == "plangraph.keeper.evidence_ci.CIAdapter"
            && !["merged_pr_for", "mode", "_slug"]
                .iter()
                .any(|field| self.adapter_fields.contains(*field))
        {
            self.scan(&mut observations, &mut requests);
        }
        json!({"observations": observations, "requests": requests})
    }

    /// Resolve the GitHub repository once, then ask only about cold immutable merge IDs.
    fn scan(&self, answers: &mut BTreeMap<String, Value>, requests: &mut usize) {
        let mut shas = BTreeSet::new();
        for key in &self.keys {
            if let Some(bare) = item_id(key) {
                for name in [key.as_str(), bare] {
                    for commit in self.commits.get(name).into_iter().flatten() {
                        let sha = commit["merge"]["sha"]
                            .as_str()
                            .or_else(|| commit["sha"].as_str());
                        if let Some(sha) = sha.filter(|sha| valid_sha(sha)) {
                            shas.insert(sha);
                        }
                    }
                }
            }
        }
        let now = self.now.unwrap_or_default();
        let miss_seconds = self.miss_seconds.unwrap_or(600.);
        for ([project, sha], (record, at)) in &self.cached {
            if project == &self.project
                && (record["checks"]["verified"] == true
                    || (now - at < miss_seconds
                        && record["checks"]["detail"] != "check_runs_unavailable"))
            {
                shas.remove(sha.as_str());
            }
        }
        if shas.is_empty() {
            return;
        }
        let Some(mode) = self.mode.as_deref().map(str::trim).filter(|mode| {
            !mode.is_empty() && !mode.eq_ignore_ascii_case("none") && !mode.starts_with("forgejo:")
        }) else {
            answers.extend(shas.into_iter().map(|sha| (sha.to_owned(), Value::Null)));
            return;
        };
        let (Some(gh), Some(target)) = (&self.gh, self.target_ref.as_deref()) else {
            return;
        };
        let budget = self.timeout_seconds.unwrap_or(20.).clamp(0., 30.);
        let deadline = Instant::now() + Duration::from_secs_f64(budget * 0.9);
        let Some((slug, branch)) = self.scope(mode, target, deadline) else {
            return;
        };
        let shas: Vec<_> = shas.into_iter().collect();
        let (rows, count) = read_associations(gh, &slug, &branch, &shas, deadline);
        // The keeper record holds no review times; only the throughput collector reads them.
        answers.extend(rows.into_iter().map(|(sha, mut row)| {
            if let Some(row) = row.as_object_mut() {
                row.remove("opened_at");
                row.remove("ready_at");
            }
            (sha, row)
        }));
        *requests += count;
    }

    /// Match the existing adapter's checkout and remote-qualified target rules.
    fn scope(&self, mode: &str, target: &str, deadline: Instant) -> Option<(String, String)> {
        let checkout = Path::new(mode).is_dir();
        let slug = if checkout {
            let origin = git(
                self.git.as_deref(),
                mode,
                &["remote", "get-url", "origin"],
                deadline,
            )?;
            let origin = gix::url::parse(origin.trim()).ok()?;
            if !origin.host()?.eq_ignore_ascii_case("github.com") {
                return None;
            }
            let path = std::str::from_utf8(origin.path_query_fragment().path.as_ref()).ok()?;
            path.trim_matches('/').trim_end_matches(".git").to_owned()
        } else {
            mode.to_owned()
        };
        split_slug(&slug)?;
        let normalized = target
            .strip_prefix("refs/remotes/")
            .map(|rest| rest.split_once('/').map_or(rest, |(_, name)| name))
            .or_else(|| target.strip_prefix("refs/heads/"));
        let branch = if let Some(branch) = normalized {
            branch
        } else if let Some((prefix, rest)) = target.split_once('/') {
            if checkout {
                let remotes = git(self.git.as_deref(), mode, &["remote"], deadline)?;
                if remotes.lines().any(|name| name == prefix) {
                    rest
                } else {
                    target
                }
            } else if prefix == "origin" {
                rest
            } else {
                target
            }
        } else {
            target
        };
        (!branch.is_empty()).then(|| (slug, branch.to_owned()))
    }
}

/// Read exact commit associations, retaining explicit misses and omitting unavailable responses.
pub(crate) fn read_associations(
    gh: &Path,
    slug: &str,
    branch: &str,
    shas: &[&str],
    deadline: Instant,
) -> (BTreeMap<String, Value>, usize) {
    let (answers, requests, _) = read_batches(gh, slug, branch, shas, deadline, QUERY_LIMIT, false);
    (answers, requests)
}

#[path = "merged_pr_diagnostics.rs"]
mod diagnostics;
use diagnostics::{read_batches, repository_name, Failure};
pub(crate) use diagnostics::{redirect, resolve_repository, telemetry_associations};

/// Read the few Git repository facts needed to establish scope.
fn git(program: Option<&Path>, cwd: &str, args: &[&str], deadline: Instant) -> Option<String> {
    let timeout = deadline.checked_duration_since(Instant::now())?;
    let output = capture(
        Command::new(program.unwrap_or(Path::new("git")))
            .current_dir(cwd)
            .args(args),
        timeout,
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

/// Execute one authenticated, read-only GraphQL query for the requested commit aliases.
fn query(
    gh: &Path,
    slug: &str,
    shas: &[&str],
    deadline: Instant,
    include_head_branch: bool,
) -> Result<Value, Failure> {
    let (owner, name) = split_slug(slug).ok_or(Failure::BadAnswer)?;
    let head_branch = if include_head_branch {
        " headRefName headRepository { nameWithOwner }"
    } else {
        ""
    };
    let mut document = format!("query {{ repository(owner: \"{owner}\", name: \"{name}\") {{ nameWithOwner defaultBranchRef {{ name }} ");
    for (index, sha) in shas.iter().enumerate() {
        write!(document, "c{index}: object(oid: \"{sha}\") {{ ... on Commit {{ oid associatedPullRequests(first: 10) {{ totalCount pageInfo {{ hasNextPage }} nodes {{ number mergedAt baseRefName baseRepository {{ nameWithOwner }} mergeCommit {{ oid }} headRefOid{head_branch} commits {{ totalCount }} createdAt timelineItems(itemTypes: [READY_FOR_REVIEW_EVENT], last: 1) {{ nodes {{ ... on ReadyForReviewEvent {{ createdAt }} }} }} }} }} }} }} ").map_err(|_| Failure::BadAnswer)?;
    }
    document.push_str("} }");
    let mut body = tempfile::tempfile().map_err(Failure::command)?;
    serde_json::to_writer(&mut body, &json!({"query": document}))
        .map_err(|_| Failure::BadAnswer)?;
    body.flush().map_err(Failure::command)?;
    body.rewind().map_err(Failure::command)?;
    let mut command = Command::new(gh);
    command
        .args(["api", "graphql", "--input", "-"])
        .stdin(Stdio::from(body));
    let output =
        capture_with_environment_until(&mut command, deadline).map_err(Failure::command)?;
    if !output.status.success() {
        return Err(Failure::response(&output.stdout, &output.stderr));
    }
    serde_json::from_slice(&output.stdout).map_err(|_| Failure::BadAnswer)
}

/// Assert repository, commit, untruncated connection and precise PR provenance.
fn parse(
    response: &Value,
    slug: &str,
    branch: &str,
    shas: &[&str],
    include_head_branch: bool,
) -> BTreeMap<String, Value> {
    if repository_name(response, slug).is_err() {
        return BTreeMap::new();
    }
    let repo = &response["data"]["repository"];
    shas.iter()
        .enumerate()
        .filter_map(|(index, sha)| {
            let commit = &repo[format!("c{index}")];
            let prs = &commit["associatedPullRequests"];
            let nodes = prs["nodes"].as_array()?;
            if commit["oid"] != *sha
                || prs["pageInfo"]["hasNextPage"] != false
                || prs["totalCount"].as_u64() != Some(nodes.len() as u64)
            {
                return None;
            }
            let mut matches = Vec::new();
            for pr in nodes {
                let number = pr["number"].as_u64().filter(|number| *number > 0)?;
                let branch_name = pr["baseRefName"].as_str()?;
                // An open PR has no merged date or immutable merge commit.
                let Some(merged_at) = pr["mergedAt"].as_str() else {
                    if !pr["mergedAt"].is_null() || pr.get("mergedAt").is_none() {
                        return None;
                    }
                    continue;
                };
                let merge = pr["mergeCommit"]["oid"]
                    .as_str()
                    .filter(|sha| valid_sha(sha))?;
                let base = pr["baseRepository"]["nameWithOwner"].as_str()?;
                if merge == *sha && branch_name == branch && same_repository(base, slug) {
                    let head = pr["headRefOid"].as_str().filter(|sha| valid_sha(sha))?;
                    if merged_at.is_empty() {
                        return None;
                    }
                    let mut association =
                        json!({"number":number,"merged_at":merged_at,"head":{"sha":head}});
                    if let Some(count) = pr["commits"]["totalCount"].as_u64() {
                        association["commit_count"] = json!(count);
                    }
                    if let Some(name) = include_head_branch
                        .then_some(pr)
                        .and_then(|pr| verified_head_branch(pr, slug))
                    {
                        association["head_branch"] = json!(name);
                    }
                    review_times(pr, &mut association);
                    matches.push(association);
                }
            }
            match matches.len() {
                0 if repo["defaultBranchRef"]["name"] == branch => {
                    Some(((*sha).to_owned(), Value::Null))
                }
                0 => None,
                1 => Some(((*sha).to_owned(), matches.pop()?)),
                _ => None,
            }
        })
        .collect()
}

/// Use only identifiable batch refs from the verified PR's own repository.
fn verified_head_branch<'a>(pr: &'a Value, slug: &str) -> Option<&'a str> {
    let repository = pr["headRepository"]["nameWithOwner"].as_str()?;
    if !same_repository(repository, slug) {
        return None;
    }
    let branch = pr["headRefName"].as_str()?;
    branch_tag(branch)?;
    let reference = format!("refs/heads/{branch}");
    gix::validate::reference::branch_name(reference.as_str().into()).ok()?;
    Some(branch)
}

/// Add when the PR was opened and last marked ready for review, where the forge says both.
/// A PR without such an event was never a draft, so it was ready when it was opened.
fn review_times(pr: &Value, association: &mut Value) {
    let Some(opened) = pr["createdAt"].as_str() else {
        return;
    };
    association["opened_at"] = json!(opened);
    let Some(events) = pr["timelineItems"]["nodes"].as_array() else {
        return;
    };
    let ready = events
        .last()
        .map_or(Some(opened), |event| event["createdAt"].as_str());
    if let Some(ready) = ready {
        association["ready_at"] = json!(ready);
    }
}

/// Restrict repository coordinates to the existing adapter's ASCII grammar.
fn split_slug(slug: &str) -> Option<(&str, &str)> {
    let (owner, name) = slug.split_once('/')?;
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    };
    (valid(owner) && valid(name)).then_some((owner, name))
}

/// Demand an exact immutable object name from both the index and the provider.
fn valid_sha(sha: &str) -> bool {
    sha.len() == 40
        && sha
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod telemetry_tests {
    use super::*;

    /// A redirect must explain why it supplied no associations.
    #[test]
    fn telemetry_rename_refuses_association_rows() {
        let sha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let response = json!({"data":{"repository":{
            "nameWithOwner":"new/example", "defaultBranchRef":{"name":"main"},
            "c0":{"oid":sha,"associatedPullRequests":{
                "totalCount":0,"pageInfo":{"hasNextPage":false},"nodes":[]
            }}
        }}});
        assert_eq!(
            repository_name(&response, "old/example"),
            Err(Failure::Renamed("new/example".into()))
        );
        assert_eq!(
            parse(&response, "NEW/Example", "main", &[sha], true).get(sha),
            Some(&Value::Null)
        );
        assert!(parse(&response, "old/example", "main", &[sha], true).is_empty());
    }
}
