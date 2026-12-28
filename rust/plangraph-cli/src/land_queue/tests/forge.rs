//! The stored GitHub answers of one repository, merge runs included.
use crate::ci_watch::github::Github;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The run of one queued pull request's merge group.
#[derive(Clone)]
pub(in crate::land_queue) struct MergeRun {
    /// The workflow it runs.
    pub path: &'static str,
    pub status: &'static str,
    /// Name and status of every job GitHub lists.
    pub jobs: Vec<(String, &'static str)>,
}

impl MergeRun {
    /// A run past its selection whose `left` unfinished jobs all run.
    pub(in crate::land_queue) fn placed(left: usize) -> Self {
        let mut jobs = vec![("Select suites for this change".to_owned(), "completed")];
        jobs.extend((0..left).map(|shard| (format!("shard {shard}"), "in_progress")));
        Self {
            path: ".github/workflows/tests.yml",
            status: "in_progress",
            jobs,
        }
    }

    /// The same run with one more job.
    pub(in crate::land_queue) fn with(mut self, name: &str, status: &'static str) -> Self {
        self.jobs.push((name.to_owned(), status));
        self
    }
}

#[derive(Default, Clone)]
pub(in crate::land_queue) struct Forge {
    pub pulls: Vec<Value>,
    pub details: BTreeMap<u64, Value>,
    /// One out-of-date pull read before the normal detail is visible.
    pub detail_once: BTreeMap<u64, Value>,
    pub queue: Vec<u64>,
    pub queue_heads: BTreeMap<u64, String>,
    /// The conclusion of the required check per head; a missing head has none.
    pub checks: BTreeMap<String, String>,
    pub statuses: BTreeMap<String, String>,
    /// The merge run per queued pull request; an entry without one is not built yet.
    pub runs: BTreeMap<u64, MergeRun>,
    pub merged_runs: BTreeMap<String, u64>,
    pub dropped_runs: Vec<Value>,
    pub group_parents: BTreeMap<String, String>,
    /// The read that fails.
    pub broken: Option<&'static str>,
}

impl Forge {
    fn fails(&self, read: &str) -> Result<(), String> {
        match self.broken {
            Some(broken) if broken == read => Err("GitHub is away".into()),
            _ => Ok(()),
        }
    }

    /// The runs of a merge commit, or the jobs of a run; its id is the pull request's number.
    fn actions(&self, rest: &str) -> Result<Vec<Value>, String> {
        if rest.starts_with("?event=merge_group&created=") {
            self.fails("merge-runs")?;
            return Ok(self.dropped_runs.clone());
        }
        // No run is running: the stops of a tick have their own forge.
        if rest.starts_with("?event=") {
            return Ok(Vec::new());
        }
        self.fails("merge-runs")?;
        if let Some(sha) = rest.strip_prefix("?head_sha=") {
            self.fails("merge-run-for-head")?;
            let sha = sha.split('&').next().unwrap();
            if let Some(id) = self.merged_runs.get(sha) {
                return Ok(vec![
                    json!({"id":id,"head_sha":sha,"status":"completed","conclusion":"success",
                    "event":"merge_group","path":".github/workflows/tests.yml"}),
                ]);
            }
            let Ok(number) = sha.parse::<u64>() else {
                return Ok(Vec::new());
            };
            return Ok(self
                .runs
                .get(&number)
                .map(|run| {
                    json!({"id": number, "status": run.status, "event": "merge_group",
                        "path": run.path, "head_sha":sha,
                        "conclusion": if run.status == "completed" { "failure" } else { "" }})
                })
                .into_iter()
                .collect());
        }
        let number: u64 = rest.split('/').nth(1).unwrap().parse().unwrap();
        Ok(self.runs[&number]
            .jobs
            .iter()
            .map(|(name, status)| json!({"name": name, "status": status, "conclusion": if *status == "completed" { "failure" } else { "" }}))
            .collect())
    }
}

impl Github for Forge {
    fn pages(&mut self, endpoint: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        if let Some(rest) = endpoint.strip_prefix("actions/runs") {
            return self.actions(rest);
        }
        let head = endpoint.split('/').nth(1).unwrap_or_default();
        if endpoint.contains("/statuses?") {
            return Ok(self
                .statuses
                .get(head)
                .map(|state| json!({"id":61,"context":"external","state":state}))
                .into_iter()
                .collect());
        }
        Ok(self
            .checks
            .get(head)
            .map(|conclusion| {
                json!({"head_sha": head, "name": "ci-gate", "app": {"id": 1},
                    "status": "completed", "conclusion": conclusion})
            })
            .into_iter()
            .collect())
    }
    fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        Err("not used".into())
    }
    fn log(&mut self, _: u64) -> Result<String, String> {
        Err("not used".into())
    }
    fn rerun(&mut self, _: u64) -> Result<(), String> {
        panic!("the tick never reruns a run")
    }
    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        if let Some(group) = endpoint.strip_prefix("commits/") {
            self.fails("replacement-parent")?;
            return Ok(json!({"sha":group,"parents":[{"sha":"8".repeat(40)},
                {"sha":self.group_parents.get(group)}]}));
        }
        if let Some(number) = endpoint.strip_prefix("pulls/") {
            let number = number.parse().map_err(|_| "invalid pull request")?;
            return self
                .detail_once
                .remove(&number)
                .or_else(|| self.details.get(&number).cloned())
                .ok_or_else(|| "missing pull request detail".into());
        }
        self.fails("required-checks")?;
        if !self.statuses.is_empty() {
            return Ok(
                json!({"checks":[{"context":"ci-gate","app_id":1}],"contexts":["external"]}),
            );
        }
        Ok(json!({"checks": [{"context": "ci-gate", "app_id": 1}]}))
    }
    fn graphql(&mut self, query: &str, _: &[(&str, &str)]) -> Result<Value, String> {
        let queue = query.contains("mergeQueue(");
        self.fails(if queue {
            "merge-queue"
        } else {
            "pull-requests"
        })?;
        let (name, nodes) = if queue {
            let entries = self
                .queue
                .iter()
                .enumerate()
                .map(|(place, number)| {
                    let commit = self
                        .runs
                        .contains_key(number)
                        .then(|| json!({"oid": format!("{number:040}")}));
                    let head = self.queue_heads.get(number).map(String::as_str).or_else(|| self.pulls.iter()
                        .find(|pull| pull["number"] == *number)
                        .and_then(|pull| pull["headRefOid"].as_str()));
                    let fallback = "0".repeat(40);
                    json!({"position": place + 1, "pullRequest": {"number": number,"headRefOid": head.unwrap_or(&fallback)},
                        "headCommit": commit})
                })
                .collect::<Vec<_>>();
            ("entries", entries)
        } else {
            ("pullRequests", self.pulls.clone())
        };
        let page = json!({"pageInfo": {"hasNextPage": false}, "nodes": nodes});
        Ok(if queue {
            json!({"data": {"repository": {"mergeQueue": {name: page}}}})
        } else {
            json!({"data": {"repository": {name: page}}})
        })
    }
}
