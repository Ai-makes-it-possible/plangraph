//! Read-only observations of CI on open pull-request heads.
use super::{failed, fix_key, github, load_tasks, sweep, Gh, Github, Result};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Match named CI Watch failures to PRs at the exact heads frozen in a train.
pub(crate) fn part_failure_owners(
    home: &Path,
    repo: &str,
    heads: &BTreeMap<u64, &str>,
) -> Result<BTreeMap<String, BTreeSet<u64>>> {
    let tasks = load_tasks(&home.join(".local/state/plangraph/ci-watch/tasks.jsonl"))?;
    let mut owners = BTreeMap::<String, BTreeSet<u64>>::new();
    for task in tasks.into_values() {
        let Some((pr, &head)) = task.pr.and_then(|pr| heads.get(&pr).map(|head| (pr, head))) else {
            continue;
        };
        let seen = task.sha.as_deref() == Some(head)
            || task
                .sightings
                .iter()
                .any(|row| row.sha.as_deref() == Some(head));
        if seen
            && task.test != fix_key::JOB_FAILURE
            && fix_key::matches_episode(&task.key, &fix_key::fix_key(repo, &task.head, &task.test))
        {
            owners.entry(task.test).or_default().insert(pr);
        }
    }
    Ok(owners)
}

/// Resolve the configured repository through the same origin CI Watch uses.
pub(crate) fn github() -> Result<Gh> {
    let output = pg_worker_core::host_command::capture(
        pg_worker_core::workspace_resolver::git_command(Path::new("."))
            .args(["remote", "get-url", "origin"]),
        std::time::Duration::from_secs(15),
    )
    .map_err(|_| "origin repository lookup failed")?;
    if !output.status.success() {
        return Err("origin repository lookup failed".into());
    }
    let origin =
        String::from_utf8(output.stdout).map_err(|_| "invalid origin repository encoding")?;
    Ok(Gh {
        repo: github::repository(&origin)?,
    })
}

/// Read the latest check runs on each open main-bound head CI Watch handles.
pub(crate) fn open_heads(gh: &mut impl Github) -> Result<Vec<Value>> {
    let pulls = gh.pages("pulls?state=open&base=main&per_page=100", None)?;
    let mut heads = Vec::new();
    for pr in pulls {
        let base = pr["base"]["ref"].as_str().ok_or("pull missing base")?;
        if base == "main" && !sweep::is_probe(&pr) {
            heads.push(pr);
        }
    }
    Ok(heads)
}

/// Pair each recent failing job with existing CI Watch fix keys for that job.
pub(crate) fn failed_jobs(
    gh: &mut impl Github,
    repo: &str,
    ci_state: &Path,
    recent: impl Fn(&Value) -> Result<bool>,
) -> Result<Vec<(String, Vec<String>)>> {
    let mut failed_jobs = Vec::new();
    let mut seen = BTreeSet::new();
    let tasks = load_tasks(&ci_state.join("tasks.jsonl"))?;
    let pulls = open_heads(gh)?;
    if pulls.is_empty() {
        return Ok(failed_jobs);
    }
    let answers = crate::github_answers::Store::from_ci_watch(ci_state, repo);
    for pull in pulls {
        let pr = pull["number"].as_u64().ok_or("missing pull number")?;
        let head = pull["head"]["sha"].as_str().ok_or("missing pull head")?;
        let marker = rerun_marker(gh, head, &pull);
        let checks = answers.checks(gh, head, marker.as_ref())?;
        for check in checks {
            if !failed(&check) || check["head_sha"] != head || !recent(&check["completed_at"])? {
                continue;
            }
            let id = check["id"].as_u64().ok_or("check missing id")?;
            if !seen.insert(id) {
                continue;
            }
            let job = check["name"].as_str().ok_or("check missing name")?;
            let keys = tasks
                .values()
                .filter(|task| {
                    task.pr == Some(pr) && task.sha.as_deref() == Some(head) && task.job == job
                })
                .map(|task| task.keeper_key.clone().unwrap_or_else(|| task.key.clone()))
                .collect();
            failed_jobs.push((format!("CI job {job} failed"), keys));
        }
    }
    Ok(failed_jobs)
}

/// Use the complete per-head run inventory so repository history cannot hide a rerun.
fn rerun_marker(gh: &mut impl Github, head: &str, pull: &Value) -> Option<Value> {
    let updated = pull["updated_at"].as_str()?;
    let runs = gh
        .inventory(
            &format!("actions/runs?head_sha={head}&per_page=100"),
            "workflow_runs",
        )
        .ok()?;
    let mut markers = runs
        .iter()
        .map(|run| {
            if run["head_sha"] != head {
                return None;
            }
            let id = run["id"].as_u64().filter(|id| *id > 0)?;
            let attempt = run["run_attempt"].as_u64().filter(|attempt| *attempt > 0)?;
            let status = run["status"].as_str().filter(|status| !status.is_empty())?;
            Some((id, attempt, status))
        })
        .collect::<Option<Vec<_>>>()?;
    markers.sort_unstable();
    Some(serde_json::json!([updated, markers]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_watch::{save_tasks, Sighting, Task};
    use serde_json::json;

    struct Forge {
        attempt: u64,
        check_reads: usize,
    }

    impl Github for Forge {
        fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>> {
            if endpoint == "pulls?state=open&base=main&per_page=100" {
                return Ok(vec![json!({"number":7,"base":{"ref":"main"},
                    "head":{"sha":"older-head"},"updated_at":"unchanged"})]);
            }
            self.inventory(endpoint, field.unwrap())
        }

        fn page(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>> {
            assert_eq!(endpoint, "actions/runs?per_page=100");
            assert_eq!(field, Some("workflow_runs"));
            Ok((2..=101)
                .map(|id| json!({"id":id,"head_sha":"newer-head","run_attempt":1,"status":"completed"}))
                .collect())
        }

        fn inventory(&mut self, endpoint: &str, field: &str) -> Result<Vec<Value>> {
            if field == "workflow_runs" {
                assert_eq!(endpoint, "actions/runs?head_sha=older-head&per_page=100");
                return Ok(vec![json!({"id":1,"head_sha":"older-head",
                    "run_attempt":self.attempt,"status":"completed"})]);
            }
            assert_eq!(field, "check_runs");
            assert_eq!(
                endpoint,
                "commits/older-head/check-runs?filter=latest&per_page=100"
            );
            self.check_reads += 1;
            let conclusion = if self.attempt == 2 {
                "success"
            } else {
                "failure"
            };
            Ok(vec![
                json!({"id":200,"name":"Tests","head_sha":"older-head",
                "completed_at":"2026-01-01T00:00:00Z","status":"completed","conclusion":conclusion}),
            ])
        }

        fn log(&mut self, _: u64) -> Result<String> {
            unreachable!()
        }

        fn rerun(&mut self, _: u64) -> Result<()> {
            unreachable!()
        }
    }

    /// An attempt outside the repository's first page can clear or reintroduce a failure.
    #[test]
    fn failed_jobs_refreshes_a_rerun_outside_the_first_workflow_page() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("ci-watch");
        let mut gh = Forge {
            attempt: 1,
            check_reads: 0,
        };
        let observe =
            |gh: &mut Forge| failed_jobs(gh, "example/repo", &state, |_| Ok(true)).unwrap();
        assert_eq!(observe(&mut gh), [("CI job Tests failed".into(), vec![])]);
        assert_eq!(observe(&mut gh).len(), 1);
        assert_eq!(gh.check_reads, 1);
        gh.attempt = 2;
        assert!(observe(&mut gh).is_empty());
        gh.attempt = 0;
        assert_eq!(observe(&mut gh).len(), 1);
        gh.attempt = 2;
        assert!(observe(&mut gh).is_empty());
        assert_eq!(gh.check_reads, 3);
        gh.attempt = 3;
        assert_eq!(observe(&mut gh).len(), 1);
        assert_eq!(gh.check_reads, 4);
    }

    #[test]
    fn part_failure_owners_require_a_named_test_at_the_frozen_pr_head_in_the_same_repo() {
        let home = tempfile::tempdir().unwrap();
        let ledger = home
            .path()
            .join(".local/state/plangraph/ci-watch/tasks.jsonl");
        std::fs::create_dir_all(ledger.parent().unwrap()).unwrap();
        let row = |repo, pr, test: &str, sha: &str| {
            let head = format!("part/{pr}");
            let key = fix_key::fix_key(repo, &head, test);
            Task {
                key,
                head,
                pr: Some(pr),
                run_id: 1,
                job: "Tests".into(),
                test: test.into(),
                excerpt: String::new(),
                priority: 0,
                keeper_defined: false,
                keeper_key: None,
                sha: Some(sha.into()),
                sightings: Vec::new(),
            }
        };
        let repo = "example/repo";
        let mut recorded = row(repo, 1, "test_case.py::test_a", "newer");
        recorded.key.push_str("-e2");
        recorded.sightings.push(Sighting {
            run_id: 2,
            sha: Some("frozen".into()),
        });
        let tasks = [
            recorded,
            row(repo, 2, "test_case.py::test_a", "stale"),
            row(repo, 3, "test_case.py::test_a", "frozen"),
            row("example/other", 2, "test_case.py::test_a", "frozen"),
            row(repo, 1, fix_key::JOB_FAILURE, "frozen"),
        ];
        save_tasks(
            &ledger,
            &tasks
                .into_iter()
                .map(|task| (task.key.clone(), task))
                .collect(),
        )
        .unwrap();
        let heads = BTreeMap::from([(1, "frozen"), (2, "frozen")]);
        assert_eq!(
            part_failure_owners(home.path(), repo, &heads).unwrap(),
            BTreeMap::from([("test_case.py::test_a".into(), BTreeSet::from([1]))])
        );
    }
}
