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
    pub queue: Vec<u64>,
    pub exact_pull: Option<Value>,
    pub exact_runs: Vec<Value>,
    pub exact_jobs: Vec<Value>,
    /// The conclusion of the required check per head; a missing head has none.
    pub checks: BTreeMap<String, String>,
    /// The merge run per queued pull request; an entry without one is not built yet.
    pub runs: BTreeMap<u64, MergeRun>,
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
        // No run is running: the stops of a tick have their own forge.
        if rest.starts_with("?event=") {
            return Ok(Vec::new());
        }
        self.fails("merge-runs")?;
        if let Some(sha) = rest.strip_prefix("?head_sha=") {
            if self.exact_pull.is_some() {
                return Ok(self.exact_runs.clone());
            }
            let number: u64 = sha.split('&').next().unwrap().parse().unwrap();
            return Ok(self
                .runs
                .get(&number)
                .map(|run| {
                    json!({"id": number, "status": run.status, "event": "merge_group",
                        "path": run.path, "head_sha": format!("{number:040}")})
                })
                .into_iter()
                .collect());
        }
        let number: u64 = rest.split('/').nth(1).unwrap().parse().unwrap();
        Ok(self.runs[&number]
            .jobs
            .iter()
            .map(|(name, status)| json!({"name": name, "status": status}))
            .collect())
    }
}

impl Github for Forge {
    fn pages(&mut self, endpoint: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        if let Some(rest) = endpoint.strip_prefix("actions/runs") {
            return self.actions(rest);
        }
        let head = endpoint.split('/').nth(1).unwrap_or_default();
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
    fn inventory(&mut self, endpoint: &str, field: &str) -> Result<Vec<Value>, String> {
        if endpoint == "actions/runs/3/attempts/2/jobs?per_page=100" && field == "jobs" {
            return Ok(self.exact_jobs.clone());
        }
        Err("unexpected attempt inventory".into())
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
    fn value(&mut self, _: &str) -> Result<Value, String> {
        self.fails("required-checks")?;
        Ok(json!({"checks": [{"context": "ci-gate", "app_id": 1}]}))
    }
    fn graphql(&mut self, query: &str, _: &[(&str, &str)]) -> Result<Value, String> {
        if query.contains("mergeQueueEntry{headCommit") {
            self.fails("handover-pull")?;
            return Ok(json!({"data": {"repository": {
                "nameWithOwner": super::SLUG, "pullRequest": self.exact_pull,
            }}}));
        }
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
                    json!({"position": place + 1, "pullRequest": {"number": number},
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
