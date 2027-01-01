//! Read and reconcile the forge state of an admitted native publication.
use super::Publication;
use crate::step_runner_shell::CommandRunner;
use pg_worker_core::batch_steps::{CiClass, Classification};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

/// Older forge clients stream adjacent JSON values for paginated output.
fn pages<T: DeserializeOwned>(raw: &str) -> Result<Vec<T>, String> {
    if raw.trim().is_empty() {
        return Err("missing forge listing page".into());
    }
    serde_json::Deserializer::from_str(raw)
        .into_iter::<T>()
        .collect::<Result<_, _>>()
        .map_err(|_| "unreadable forge listing".into())
}

pub(super) struct Forge<'a, R> {
    runner: &'a mut R,
    cwd: &'a Path,
    publication: &'a Publication,
}

impl<'a, R: CommandRunner> Forge<'a, R> {
    /// Use the admitted command transport and explicit repository for every forge request.
    pub(super) fn new(runner: &'a mut R, cwd: &'a Path, publication: &'a Publication) -> Self {
        Self {
            runner,
            cwd,
            publication,
        }
    }

    /// Execute one forge command using the writer's admitted tools.
    fn gh(&mut self, args: &[&str]) -> Result<String, String> {
        let argv: Vec<_> = std::iter::once("gh")
            .chain(args.iter().copied())
            .map(str::to_owned)
            .collect();
        self.runner.run(self.cwd, &argv)
    }

    /// Read a single object in the admitted repository.
    fn get(&mut self, object: &str) -> Result<Value, String> {
        let path = format!("repos/{}/{object}", self.publication.vote.repository);
        serde_json::from_str(&self.gh(&["api", &path])?)
            .map_err(|_| format!("unreadable forge response for {path}"))
    }

    /// Observe all candidates before deciding whether creation could be safe.
    fn find(&mut self) -> Result<Option<u64>, String> {
        let repo = &self.publication.vote.repository;
        let (owner, _) = repo.split_once('/').ok_or("invalid admitted repository")?;
        let endpoint = format!("repos/{repo}/pulls");
        let selector = format!("head={owner}:{}", self.publication.branch);
        let raw = self.gh(&[
            "api",
            "--method",
            "GET",
            "--paginate",
            &endpoint,
            "-f",
            &selector,
            "-f",
            "state=all",
            "-f",
            "per_page=100",
        ])?;
        let mut found = None;
        for page in pages::<Vec<Value>>(&raw)? {
            for pull in page {
                let state = pull["state"]
                    .as_str()
                    .filter(|state| matches!(*state, "open" | "closed"))
                    .ok_or("unreadable pull request state")?;
                let head = pull["head"]["sha"]
                    .as_str()
                    .ok_or("missing pull request head")?;
                if state == "open" || head == self.publication.head {
                    let pr = pull["number"]
                        .as_u64()
                        .filter(|pr| *pr > 0)
                        .ok_or("missing pull request number")?;
                    if found.replace(pr).is_some() {
                        return Err("ambiguous pull request listing for the admitted branch".into());
                    }
                }
            }
        }
        Ok(found)
    }

    /// Persist the creation intent before sending a request with an ambiguous outcome.
    pub(super) fn ready(
        &mut self,
        prior_intent: bool,
        before_create: impl FnOnce() -> Result<(), String>,
    ) -> Result<u64, String> {
        let pr = match self.find()? {
            Some(pr) => pr,
            None if prior_intent => {
                return Err("pull request creation is unconfirmed for the admitted head".into())
            }
            None => {
                self.branch_head()?;
                before_create()?;
                let publication = self.publication;
                self.gh(&[
                    "pr",
                    "create",
                    "--repo",
                    &publication.vote.repository,
                    "--base",
                    "main",
                    "--head",
                    &publication.branch,
                    "--title",
                    &publication.vote.batch_id,
                    "--body",
                    &publication.body,
                ])?;
                self.find()?
                    .ok_or("created pull request is unconfirmed for the admitted head")?
            }
        };
        self.pull(pr)?;
        Ok(pr)
    }

    /// Confirm the previously published lane before creating a PR for it.
    fn branch_head(&mut self) -> Result<(), String> {
        let branch = &self.publication.branch;
        let escaped = branch
            .split('/')
            .map(|part| url::form_urlencoded::byte_serialize(part.as_bytes()).collect::<String>())
            .collect::<Vec<_>>()
            .join("/");
        let row = self.get(&format!("git/ref/heads/{escaped}"))?;
        if row["ref"] != format!("refs/heads/{branch}")
            || row["object"]["type"] != "commit"
            || row["object"]["sha"] != self.publication.head
        {
            return Err("forge lane differs from the already published reviewed head".into());
        }
        Ok(())
    }

    /// Verify the ready PR and its review attribution before using its number.
    pub(super) fn pull(&mut self, pr: u64) -> Result<(), String> {
        let row = self.get(&format!("pulls/{pr}"))?;
        let publication = self.publication;
        let attribution = row["body"].as_str().map(|body| {
            body.lines()
                .map(str::trim)
                .filter(|line| {
                    ["Plan-Item:", "Plan-Item-Part:", "Review-Run:"]
                        .iter()
                        .any(|prefix| line.starts_with(*prefix))
                })
                .collect::<BTreeSet<_>>()
        });
        if pr == 0
            || row["number"] != pr
            || row["state"] != "open"
            || row["draft"] != false
            || row["base"]["ref"] != "main"
            || row["head"]["ref"] != publication.branch
            || row["head"]["sha"] != publication.head
            || !publication.same_repo(&row["base"]["repo"]["full_name"])
            || !publication.same_repo(&row["head"]["repo"]["full_name"])
            || attribution != Some(publication.body.lines().collect::<BTreeSet<_>>())
        {
            return Err(format!(
                "pull request #{pr} differs from the ready publication"
            ));
        }
        Ok(())
    }

    /// Require the current required rollup to include a passing job from the pinned attempt.
    fn required_checks(&mut self, pr: u64, ci: &CiClass) -> Result<(), String> {
        let publication = self.publication;
        let repo = &publication.vote.repository;
        let raw = self.gh(&[
            "pr",
            "checks",
            &pr.to_string(),
            "--repo",
            repo,
            "--required",
            "--json",
            "bucket,link",
        ])?;
        let rows: Vec<Value> =
            serde_json::from_str(&raw).map_err(|_| "unreadable required checks")?;
        let refuse = "the exact pull request requires current green checks from the saved attempt";
        if rows
            .iter()
            .any(|row| row["bucket"] != "pass" && row["bucket"] != "skipping")
        {
            return Err(refuse.into());
        }
        let prefix = format!("{repo}/actions/runs/{}/job/", ci.run);
        let linked = rows
            .iter()
            .filter(|row| row["bucket"] == "pass")
            .filter_map(|row| {
                let (host, path) = row["link"]
                    .as_str()?
                    .strip_prefix("https://")?
                    .split_once('/')?;
                let (parent, job) = path.split_at_checked(prefix.len())?;
                if host.is_empty() || !parent.eq_ignore_ascii_case(&prefix) {
                    return None;
                }
                job.split('?').next()?.parse::<u64>().ok()
            })
            .collect::<BTreeSet<_>>();
        if linked.is_empty() {
            return Err(refuse.into());
        }
        let endpoint = format!(
            "repos/{repo}/actions/runs/{}/attempts/{}/jobs?per_page=100",
            ci.run, ci.attempt
        );
        let mut matched = false;
        for page in pages::<Value>(&self.gh(&["api", "--paginate", &endpoint])?)? {
            let jobs = page["jobs"].as_array().ok_or("missing workflow jobs")?;
            matched |= jobs.iter().any(|job| {
                job["run_id"] == ci.run
                    && (job["run_attempt"].is_null() || job["run_attempt"] == ci.attempt)
                    && job["head_sha"] == publication.head
                    && job["status"] == "completed"
                    && job["conclusion"] == "success"
                    && job["id"]
                        .as_u64()
                        .is_some_and(|id| id > 0 && linked.contains(&id))
            });
        }
        if !matched {
            return Err(refuse.into());
        }
        Ok(())
    }

    /// Verify the qualifying workflow is still on the recorded completed attempt.
    fn workflow(&mut self, pr: u64, ci: &CiClass) -> Result<(), String> {
        let run = self.get(&format!("actions/runs/{}", ci.run))?;
        let publication = self.publication;
        let belongs = run["event"] == "push"
            || run["event"] == "pull_request"
                && run["pull_requests"]
                    .as_array()
                    .is_some_and(|pulls| pulls.iter().any(|pull| pull["number"] == pr));
        if ci.run == 0
            || ci.attempt == 0
            || run["id"] != ci.run
            || run["run_attempt"] != ci.attempt
            || run["head_sha"] != publication.head
            || run["head_branch"] != publication.branch
            || !publication.same_repo(&run["repository"]["full_name"])
            || !publication.same_repo(&run["head_repository"]["full_name"])
            || !belongs
            || run["status"] != "completed"
        {
            return Err("CI workflow does not match the completed publication attempt".into());
        }
        let green = matches!(ci.classification, Classification::Green);
        let valid = match run["conclusion"].as_str() {
            Some("success") => green,
            Some(
                "failure" | "timed_out" | "cancelled" | "action_required" | "startup_failure"
                | "stale",
            ) => !green,
            _ => false,
        };
        if !valid {
            return Err("CI workflow conclusion disagrees with the saved classification".into());
        }
        Ok(())
    }

    /// Re-read the workflow and current required checks on the exact ready PR.
    pub(super) fn ci(&mut self, pr: u64, ci: &CiClass) -> Result<(), String> {
        self.pull(pr)?;
        self.workflow(pr, ci)?;
        if matches!(ci.classification, Classification::Green) {
            self.required_checks(pr, ci)?;
            self.workflow(pr, ci)?;
        }
        self.pull(pr)
    }
}
