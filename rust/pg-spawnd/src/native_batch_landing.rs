//! Publish the exact reviewed branch and hand its ready pull request to the land queue.
use super::{Actions, CommandRunner, Driver};
use pg_worker_core::{
    batch_steps::{CiClass, Classification, Handover, Push},
    github_checks::{self, CheckEvidence, Gate},
    run::chain_record::{self, Landing, LandingCi, Receipt, Vote},
};
use serde_json::Value;
use std::time::{Duration, Instant};

impl Actions {
    fn gh(&mut self, args: &[&str]) -> Result<String, String> {
        let argv = std::iter::once("gh")
            .chain(args.iter().copied())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        self.shell.runner.run(&self.host.cwd, &argv)
    }

    fn get(&mut self, endpoint: &str) -> Result<Value, String> {
        let endpoint = format!("repos/{}/{endpoint}", self.services.repo);
        serde_json::from_str(&self.gh(&["api", &endpoint])?)
            .map_err(|_| format!("unreadable GitHub response for {endpoint}"))
    }

    fn pages(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        let endpoint = format!("repos/{}/{endpoint}", self.services.repo);
        github_checks::parse_pages(&self.gh(&["api", "--paginate", &endpoint])?, field)
    }

    /// Attribute the ready pull request to the same writer-owned range as the head gate.
    pub(super) fn pull_request_body(&self, head: &str) -> Result<String, String> {
        let vote = self.accepted_vote(head)?;
        if vote.detail.seats.is_empty() {
            return Err("accepted vote has no review seat".into());
        }
        let git = |args: &[&str]| pg_spawnd::head_gate::git(&self.host.cwd, args);
        let range = format!("{}..{head}", self.services.base);
        let upstream = git(&["rev-parse", "--verify", "refs/remotes/origin/main"])
            .ok()
            .map(|sha| format!("^{sha}"));
        let mut lines = Vec::new();
        for trailer in ["Plan-Item", "Plan-Item-Part"] {
            let format = format!("--format=%(trailers:key={trailer},valueonly,unfold)");
            let mut args = vec!["log", &format, &range];
            args.extend(upstream.as_deref());
            args.push("--");
            let values = git(&args)?;
            for key in values.lines().map(str::trim).filter(|key| !key.is_empty()) {
                if !self.items.iter().any(|item| item == key) {
                    return Err(format!(
                        "pull request item {key} is outside the admitted roster"
                    ));
                }
                lines.push(format!("{trailer}: {key}"));
            }
        }
        lines.sort();
        lines.dedup();
        for item in &vote.common.items {
            lines.extend(
                vote.detail
                    .seats
                    .iter()
                    .map(|seat| format!("Review-Run: {} {} {head}", item.key, seat.run_id)),
            );
        }
        Ok(lines.join("\n"))
    }

    fn accepted_vote(&self, head: &str) -> Result<Receipt<Vote>, String> {
        let vote = chain_record::review_vote(&self.host.state, &self.record)
            .map_err(|error| error.to_string())?
            .filter(|vote| {
                vote.common.state == "accepted"
                    && vote.detail.head == head
                    && vote.common.repository == self.services.repo
                    && vote
                        .common
                        .items
                        .iter()
                        .map(|item| &item.key)
                        .eq(&self.items)
            })
            .ok_or_else(|| {
                "ready pull request requires vote.json for the exact admitted head and roster"
                    .to_owned()
            })?;
        if let Some(run) = pg_worker_core::landing_vote::independent_high(
            &self.host.state,
            head,
            &vote.detail.writer_families,
            &|| pg_worker_core::writer_families::python_command(self.host.python_src.as_deref()),
        )
        .map_err(|error| error.to_string())?
        {
            return Err(format!(
                "completed independent review {run} names a HIGH on this head"
            ));
        }
        Ok(vote)
    }

    fn find_pull_request(&mut self, branch: &str, head: &str) -> Result<Option<u64>, String> {
        let owner = self
            .services
            .repo
            .split_once('/')
            .ok_or("invalid batch repository")?
            .0;
        let selector = format!("head={owner}:{branch}");
        let endpoint = format!("repos/{}/pulls", self.services.repo);
        // Pass branch and owner as an encoded query field, even for branch names containing '/'.
        let response = self.gh(&[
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
        let pulls = github_checks::parse_pages(&response, None)?;
        if pulls.iter().any(|pull| {
            !matches!(pull["state"].as_str(), Some("open" | "closed"))
                || pull["head"]["sha"].as_str().is_none()
        }) {
            return Err("GitHub returned an unreadable pull request listing".into());
        }
        let matches = pulls
            .iter()
            .filter(|pull| pull["state"] == "open" || pull["head"]["sha"] == head)
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [] => Ok(None),
            [pull] => pull["number"]
                .as_u64()
                .filter(|number| *number > 0)
                .map(Some)
                .ok_or_else(|| "GitHub returned an invalid pull request number".into()),
            _ => Err("more than one open pull request uses the batch branch".into()),
        }
    }

    /// Create a ready pull request only while the launcher still holds its claim.
    pub(super) fn ready_pull_request(&mut self, head: &str, body: &str) -> Result<Push, String> {
        let branch = self.shell.config.branch.clone();
        let pr = match self.find_pull_request(&branch, head)? {
            Some(number) => number,
            None => {
                let slug = self.services.repo.clone();
                let title = self.batch_key.clone();
                if self.services.uses_launcher_admission() {
                    self.renew()?;
                }
                self.gh(&[
                    "pr", "create", "--repo", &slug, "--base", "main", "--head", &branch,
                    "--title", &title, "--body", body,
                ])?;
                self.find_pull_request(&branch, head)?
                    .ok_or("created pull request is not visible")?
            }
        };
        let recovered_draft = self.record["pipeline_progress"]
            == serde_json::json!({"stage":"pushed","head":head})
            && self.record["pull_request"].is_null();
        let mut found = self.read_pull(head, pr, recovered_draft)?;
        if found["draft"] == true {
            // Version 1 saved the pushed milestone before it published the push row.
            let slug = self.services.repo.clone();
            let number = pr.to_string();
            self.renew()?;
            self.gh(&["pr", "edit", &number, "--repo", &slug, "--body", body])?;
            found = self.read_pull(head, pr, true)?;
            Self::verify_body(pr, &found, body)?;
            self.renew()?;
            self.gh(&["pr", "ready", &number, "--repo", &slug])?;
            found = self.verify_pull_request(head, pr)?;
        }
        Self::verify_body(pr, &found, body)?;
        Ok(Push { pr })
    }

    /// Confirm that the forge retained all exact item and vote lines.
    fn verify_body(pr: u64, found: &Value, body: &str) -> Result<(), String> {
        let actual = found["body"].as_str().unwrap_or_default();
        if !body
            .lines()
            .all(|line| actual.lines().any(|found| found.trim_end() == line))
        {
            return Err(format!(
                "pull request #{pr} is missing exact item or review lines from the batch vote"
            ));
        }
        Ok(())
    }

    /// Read back the open pull request bound to the admitted branch, base and head.
    fn read_pull(&mut self, head: &str, pr: u64, allow_draft: bool) -> Result<Value, String> {
        let detail = self.get(&format!("pulls/{pr}"))?;
        let same_repo = |value: &Value| {
            value
                .as_str()
                .is_some_and(|repo| repo.eq_ignore_ascii_case(&self.services.repo))
        };
        if detail["number"] == pr
            && detail["state"] == "open"
            && (detail["draft"] == false || allow_draft && detail["draft"] == true)
            && detail["base"]["ref"] == "main"
            && same_repo(&detail["base"]["repo"]["full_name"])
            && detail["head"]["ref"] == self.shell.config.branch
            && detail["head"]["sha"] == head
            && same_repo(&detail["head"]["repo"]["full_name"])
        {
            return Ok(detail);
        }
        Err(format!(
            "pull request #{pr} does not match the admitted repository, main base, branch and head"
        ))
    }

    /// Require that GitHub reports the exact admitted pull request as ready.
    pub(super) fn verify_pull_request(&mut self, head: &str, pr: u64) -> Result<Value, String> {
        self.read_pull(head, pr, false)
    }

    pub(super) fn wait_for_ci(&mut self, head: &str, pr: u64) -> Result<CiClass, String> {
        let now = chrono::Utc::now().timestamp();
        if self.record["ci_wait"]["head"] != head || self.record["ci_wait"]["pr"] != pr {
            self.record["ci_wait"] = serde_json::json!({"head":head,"pr":pr,"started":now});
            self.host.save(&self.record)?;
        }
        let started = self.record["ci_wait"]["started"]
            .as_i64()
            .filter(|started| *started <= now)
            .ok_or("invalid saved CI wait start")?;
        let left = (30 * 60_i64)
            .saturating_sub(now.saturating_sub(started))
            .max(0) as u64;
        let deadline = Instant::now() + Duration::from_secs(left);
        self.shell.runner.deadline = Some(deadline);
        let result = self.read_ci_until(head, pr, deadline);
        self.shell.runner.deadline = None;
        result
    }

    fn read_ci_until(&mut self, head: &str, pr: u64, deadline: Instant) -> Result<CiClass, String> {
        let branch = self.shell.config.branch.clone();
        poll_ci(
            || {
                if self.claim.is_some() {
                    if let Err(reason) = self.renew() {
                        return if super::batch_review::keeper_unavailable(&reason) {
                            Err(reason)
                        } else {
                            Err(format!("claim refused: {reason}"))
                        };
                    }
                }
                self.verify_pull_request(head, pr)?;
                let required = github_checks::required_checks(|endpoint| self.get(endpoint))?;
                let mut checks = Vec::new();
                let gate = github_checks::gates_with_checks(
                    |endpoint, field| self.pages(endpoint, field),
                    head,
                    &required,
                    |check| checks.push(check.clone()),
                )?;
                let classification = match gate {
                    Gate::Pending => return Ok(None),
                    Gate::Green(_) => Classification::Green,
                    Gate::Red(_) => Classification::Red,
                };
                let green = matches!(classification, Classification::Green);
                if !green
                    || !checks
                        .iter()
                        .any(|check| check["app"]["slug"] == "github-actions")
                {
                    let checks = checks
                        .iter()
                        .filter_map(CheckEvidence::from_observation)
                        .filter(|check| check.valid_for(green))
                        .collect();
                    return Ok(Some(CiClass {
                        classification,
                        evidence: LandingCi::Checks { checks },
                    }));
                }
                let runs = self.pages(
                    &format!("actions/runs?head_sha={head}&per_page=100"),
                    Some("workflow_runs"),
                )?;
                let mut matching = runs
                    .into_iter()
                    .filter(|run| {
                        run["head_sha"] == head
                            && run["head_branch"] == branch
                            && run["status"] == "completed"
                            && (run["event"] == "push"
                                || run["event"] == "pull_request"
                                    && run["pull_requests"].as_array().is_some_and(|pulls| {
                                        pulls.is_empty()
                                            || pulls.iter().any(|row| row["number"] == pr)
                                    }))
                    })
                    .filter_map(|row| {
                        Some((
                            row["id"].as_u64()?,
                            u32::try_from(row["run_attempt"].as_u64()?).ok()?,
                            row["check_suite_id"].as_u64()?,
                        ))
                    })
                    .filter(|(run, attempt, _)| *run > 0 && *attempt > 0)
                    .collect::<Vec<_>>();
                matching.sort_unstable_by_key(|(run, _, _)| std::cmp::Reverse(*run));
                for (run, attempt, suite) in matching {
                    let ids = checks
                        .iter()
                        .filter(|check| {
                            check["check_suite"]["id"] == suite
                                && check["app"]["slug"] == "github-actions"
                        })
                        .filter_map(|check| check["id"].as_u64())
                        .collect::<Vec<_>>();
                    if ids.is_empty() {
                        continue;
                    }
                    let jobs = self.pages(
                        &format!("actions/runs/{run}/attempts/{attempt}/jobs?per_page=100"),
                        Some("jobs"),
                    )?;
                    if jobs.iter().any(|job| {
                        job["check_run_url"]
                            .as_str()
                            .and_then(|url| url.rsplit_once("/check-runs/"))
                            .and_then(|(_, id)| id.parse::<u64>().ok())
                            .is_some_and(|id| ids.contains(&id))
                    }) {
                        return Ok(Some(CiClass {
                            classification,
                            evidence: LandingCi::Workflow { run, attempt },
                        }));
                    }
                }
                let checks = checks
                    .iter()
                    .filter_map(CheckEvidence::from_observation)
                    .filter(|check| check.valid_for(true))
                    .collect::<Vec<_>>();
                Ok((!checks.is_empty()).then_some(CiClass {
                    classification,
                    evidence: LandingCi::Checks { checks },
                }))
            },
            Instant::now,
            std::thread::sleep,
            deadline.saturating_duration_since(Instant::now()),
        )
    }

    pub(super) fn write_handover(
        &mut self,
        head: &str,
        pr: u64,
        evidence: &LandingCi,
    ) -> Result<Handover, String> {
        let mut common = self.accepted_vote(head)?.common;
        let state = &self.host.state;
        let id = &self.host.run_id;
        let previous =
            chain_record::read::<Landing>(state, id).map_err(|error| error.to_string())?;
        let ci = Some(evidence.clone());
        if let Some(previous) = &previous {
            if previous.common.state == "handed over"
                && previous.common.repository == common.repository
                && previous.common.batch_id == common.batch_id
                && previous.common.items == common.items
                && previous.detail.reviewed_head == head
                && previous.detail.number == pr
                && previous.detail.ci == ci
            {
                return Ok(Handover { pr });
            }
            if previous.detail.reviewed_head == head
                || previous.common.repository != common.repository
                || previous.common.batch_id != common.batch_id
                || previous.common.items != common.items
            {
                return Err("landing.json already names a different handover for this run".into());
            }
        }
        self.renew()?;
        self.verify_pull_request(head, pr)?;
        let state = &self.host.state;
        let id = &self.host.run_id;
        let now = chrono::Utc::now();
        common.state = "handed over".into();
        common.reason = None;
        common.time = now;
        common.attempt = previous
            .as_ref()
            .map_or(Some(1), |row| row.common.attempt.checked_add(1))
            .ok_or("landing handover attempt overflow")?;
        chain_record::write(
            state,
            &Receipt {
                common,
                detail: Landing {
                    number: pr,
                    reviewed_head: head.into(),
                    ci,
                    merge_run_id: None,
                    merge_commit: None,
                    merge_time: None,
                    since: now,
                },
            },
        )
        .map_err(|error| error.to_string())?;
        let saved = chain_record::read_bound::<Landing>(state, id, None)
            .map_err(|error| error.to_string())?;
        if saved
            .as_ref()
            .is_none_or(|row| row.detail.number != pr || row.detail.reviewed_head != head)
        {
            return Err("landing handover is missing from the writer run".into());
        }
        Ok(Handover { pr })
    }
}

fn poll_ci(
    mut read: impl FnMut() -> Result<Option<CiClass>, String>,
    mut now: impl FnMut() -> Instant,
    mut wait: impl FnMut(Duration),
    limit: Duration,
) -> Result<CiClass, String> {
    let deadline = now() + limit;
    let mut last_error = None;
    while now() < deadline {
        match read() {
            Ok(Some(answer)) => return Ok(answer),
            Ok(None) => last_error = None,
            Err(error)
                if error.starts_with("pull request #") || error.starts_with("claim refused:") =>
            {
                return Err(error)
            }
            Err(error) => last_error = Some(error),
        }
        wait(Duration::from_secs(15).min(deadline.saturating_duration_since(now())));
    }
    let reason = "gate timed out: waiting for the exact pull request CI attempt";
    Err(last_error.map_or_else(|| reason.into(), |error| format!("{reason}: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_ci_is_asked_again() {
        let mut observations = [
            None,
            Some(CiClass {
                classification: Classification::Green,
                evidence: LandingCi::Workflow {
                    run: 17,
                    attempt: 2,
                },
            }),
        ]
        .into_iter();
        let mut waits = 0;
        let result = poll_ci(
            || Ok(observations.next().unwrap()),
            Instant::now,
            |_| waits += 1,
            Duration::from_secs(60),
        )
        .unwrap();
        assert_eq!(
            result.evidence,
            LandingCi::Workflow {
                run: 17,
                attempt: 2
            }
        );
        assert_eq!(waits, 1);
    }

    #[test]
    fn a_transient_ci_read_failure_waits_inside_the_same_attempt() {
        let mut probes = 0;
        let mut waits = 0;
        let result = poll_ci(
            || {
                probes += 1;
                if probes == 1 {
                    return Err("GitHub is away".into());
                }
                Ok(Some(CiClass {
                    classification: Classification::Green,
                    evidence: LandingCi::Workflow {
                        run: 17,
                        attempt: 2,
                    },
                }))
            },
            Instant::now,
            |_| waits += 1,
            Duration::from_secs(30),
        )
        .unwrap();
        assert!(matches!(result.classification, Classification::Green));
        assert_eq!((probes, waits), (2, 1));
    }
}

#[cfg(test)]
pub(super) fn write_fixture_vote(root: &std::path::Path, base: &str, head: &str) {
    use serde_json::json;
    let vote: Receipt<Vote> = serde_json::from_value(json!({
        "schema":1,"batch_id":"run-fixture","writer_run_id":"run-fixture",
        "repository":"demo/repo","items":[{"key":"demo:ONE","revision":"r1"}],
        "time":"2026-12-26T12:00:00Z","attempt":1,"state":"accepted",
        "head":head,"basis":{"head":head,"base":base},"writer_families":["openai"],
        "seats":[{"computer":"fixture","run_id":"run-review","served_family":"anthropic",
            "served_model":"claude-sonnet-5-6","from":base,"through":head,
            "verdict":"ACCEPT","high":0,"med":0,"low":0,"guarded_paths":""}],
        "waiting":[],"witnesses":{"run-review":"witnessed"}
    }))
    .unwrap();
    chain_record::write(root, &vote).unwrap();
}

#[cfg(test)]
pub(super) fn fixture_github(tools: &std::path::Path, head: &str, body: &str) {
    use pg_worker_core::executable_test_support::write_private_executable;
    use serde_json::json;
    use std::fs;
    let detail = json!({"number":7,"state":"open","draft":false,"body":body,
            "head":{"sha":head,"ref":"lane/fixture","repo":{"full_name":"demo/repo"}},
            "base":{"ref":"main","repo":{"full_name":"demo/repo"}}});
    fs::write(tools.join("fixture-pull.json"), detail.to_string()).unwrap();
    fs::write(tools.join("fixture-checks.json"), json!({"check_runs":[{
        "head_sha":head,"id":53,"check_suite":{"id":11},"name":"ci-gate","app":{"id":1,"slug":"github-actions"},"status":"completed","conclusion":"success"
    }]}).to_string()).unwrap();
    fs::write(tools.join("fixture-workflow.json"), json!({"workflow_runs":[{
        "head_sha":head,"head_branch":"lane/fixture","event":"pull_request",
        "pull_requests":[{"number":7}],"id":19,"run_attempt":2,"check_suite_id":11,"status":"completed","conclusion":"success"
    }]}).to_string()).unwrap();
    write_private_executable(
        tools.join("gh"),
        r#"#!/bin/sh
forge=$(dirname "$0")
: > "$0.called"
case "$*" in
  *"repos/demo/repo/pulls/7") cat "$forge/fixture-pull.json";;
  *"GET --paginate repos/demo/repo/pulls"*)
    if [ -f "$forge/fixture-pr-created" ]; then printf '['; cat "$forge/fixture-pull.json"; printf ']\n'; else printf '%s\n' '[]'; fi;;
  "pr create --repo demo/repo --base main --head lane/fixture"*)
    case "$*" in *--draft*) exit 90;; esac
    printf '%s\n' "$*" >> "$forge/fixture-pr-created"
    while [ "$#" -gt 0 ] && [ "$1" != --body ]; do shift; done
    [ "$#" -eq 2 ] || exit 93
    printf '%s' "$2" > "$forge/fixture-pr-body"
    if [ -f "$forge/fixture-lose-reply" ]; then exit 91; fi;;
  *required_status_checks*)
    if [ -f "$forge/fixture-statuses.json" ]; then printf '%s\n' '{"checks":[],"contexts":["ci-gate"]}';
    else printf '%s\n' '{"checks":[{"context":"ci-gate","app_id":1}]}'; fi;;
  *statuses\?*) cat "$forge/fixture-statuses.json";;
  *check-runs*) cat "$forge/fixture-checks.json";;
  *actions/runs/19/attempts/2/jobs*) printf '%s\n' '{"jobs":[{"check_run_url":"https://example.invalid/repos/demo/repo/check-runs/53"}]}';;
  *actions/runs/20/attempts/4/jobs*) printf '%s\n' '{"jobs":[{"check_run_url":"https://example.invalid/repos/demo/repo/check-runs/54"}]}';;
  *actions/runs*event=pull_request*)
    if [ -f "$forge/fixture-push-workflow" ]; then printf '%s\n' '{"workflow_runs":[]}';
    else cat "$forge/fixture-workflow.json"; fi;;
  *actions/runs*) cat "$forge/fixture-workflow.json";;
  *) exit 99;;
esac
"#,
    );
}

#[cfg(test)]
mod fixture_tests {
    use super::{
        super::tests::{args, fixture, git, host, services},
        *,
    };
    use pg_spawnd::step_runner::StepActions;
    use serde_json::json;
    use std::{fs, path::Path};

    fn setup() -> (tempfile::TempDir, Actions, String) {
        let (root, run, tools) = fixture();
        let repo = root.path().join("repo");
        let base = git(&repo, &["rev-parse", "HEAD"]);
        git(
            &repo,
            &[
                "commit",
                "--allow-empty",
                "-qm",
                "Fixture\n\nPlan-Item: demo:ONE",
            ],
        );
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let args = args(&run, &repo, &root.path().join("brief.md"), &base);
        let mut actions = Actions::new(
            host(root.path(), &run, &repo, &tools),
            json!({"run_id":"run-fixture","role":"implement","final_head":head}),
            services(root.path(), &run, &tools, &base),
            &args,
            "lane/fixture".into(),
        );
        write_fixture_vote(root.path(), &base, &head);
        let body = actions.pull_request_body(&head).unwrap();
        fixture_github(&tools, &head, &body);
        actions.record["final_head"] = json!(head);
        (root, actions, head)
    }

    /// Merging main into the branch adds no attribution to the ready pull request.
    #[test]
    fn pull_request_body_uses_only_writer_owned_commits_after_refresh() {
        let (_root, mut actions, head) = setup();
        let repo = &actions.host.cwd;
        let base = &actions.services.base;
        let tree = git(repo, &["rev-parse", &format!("{head}^{{tree}}")]);
        let main = git(
            repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                base,
                "-m",
                "Upstream\n\nPlan-Item: demo:FOREIGN\nPlan-Item-Part: demo:FOREIGN",
            ],
        );
        git(repo, &["update-ref", "refs/remotes/origin/main", &main]);
        let mut vote = chain_record::read::<Vote>(&actions.host.state, "run-fixture")
            .unwrap()
            .unwrap();
        for (part, allowed) in [("demo:ONE", true), ("demo:FOREIGN", false)] {
            let refreshed = git(
                repo,
                &[
                    "commit-tree",
                    &tree,
                    "-p",
                    &head,
                    "-p",
                    &main,
                    "-m",
                    &format!("Refresh\n\nPlan-Item: demo:ONE\nPlan-Item-Part: {part}"),
                ],
            );
            vote.common.attempt += 1;
            vote.detail.head = refreshed.clone();
            vote.detail.basis["head"] = json!(refreshed);
            vote.detail.seats[0].through.clone_from(&refreshed);
            chain_record::write(&actions.host.state, &vote).unwrap();
            actions.record["final_head"] = json!(refreshed);
            let body = actions.pull_request_body(&refreshed);
            if allowed {
                assert_eq!(
                    body.unwrap(),
                    format!("Plan-Item-Part: demo:ONE\nPlan-Item: demo:ONE\nReview-Run: demo:ONE run-review {refreshed}")
                );
            } else {
                assert_eq!(
                    body.unwrap_err(),
                    "pull request item demo:FOREIGN is outside the admitted roster"
                );
            }
        }
    }

    /// The native gate still requires a full item trailer even when the part names the assigned item.
    #[test]
    fn batch_head_gate_requires_plan_item_on_a_writer_commit() {
        let (_root, actions, _) = setup();
        let cwd = &actions.host.cwd;
        git(
            cwd,
            &[
                "commit",
                "--allow-empty",
                "-qm",
                "Only a part\n\nPlan-Item-Part: demo:ONE",
            ],
        );
        let head = git(cwd, &["rev-parse", "HEAD"]);
        let result = pg_spawnd::head_gate::run(&pg_spawnd::head_gate::Gate {
            cwd,
            base: &actions.services.base,
            head: &head,
            keys: &actions.items,
            words: None,
        });
        assert_eq!(
            result.unwrap_err(),
            format!("commit {head}: missing Plan-Item trailer")
        );
    }

    #[test]
    fn a_restart_opens_no_second_pull_request_and_the_pull_is_ready() {
        let (root, mut actions, head) = setup();
        let tools = root.path().join("tools");
        let body = actions.pull_request_body(&head).unwrap();
        assert!(body.lines().any(|line| line == "Plan-Item: demo:ONE"));
        assert!(body
            .lines()
            .any(|line| line == format!("Review-Run: demo:ONE run-review {head}")));
        fs::write(tools.join("fixture-lose-reply"), "").unwrap();
        assert!(actions
            .ready_pull_request(&head, &body)
            .unwrap_err()
            .contains("exited 91"));
        assert_eq!(actions.ready_pull_request(&head, &body).unwrap().pr, 7);
        assert_eq!(actions.ready_pull_request(&head, &body).unwrap().pr, 7);
        let created = fs::read_to_string(tools.join("fixture-pr-created")).unwrap();
        assert_eq!(created.matches("pr create").count(), 1);
        assert!(!created.contains("--draft"));
        assert_eq!(
            fs::read_to_string(tools.join("fixture-pr-body")).unwrap(),
            body
        );
        let fixture = tools.join("fixture-pull.json");
        let mut pull: Value = serde_json::from_slice(&fs::read(&fixture).unwrap()).unwrap();
        for (path, value) in [
            ("/draft", json!(true)),
            ("/head/sha", json!("0".repeat(40))),
            ("/head/ref", json!("another")),
            ("/head/repo/full_name", json!("demo/another")),
            ("/base/ref", json!("other")),
            ("/base/repo/full_name", json!("demo/another")),
        ] {
            let old = std::mem::replace(pull.pointer_mut(path).unwrap(), value);
            fs::write(&fixture, pull.to_string()).unwrap();
            assert!(
                actions
                    .ready_pull_request(&head, &body)
                    .unwrap_err()
                    .contains("does not match"),
                "{path}"
            );
            *pull.pointer_mut(path).unwrap() = old;
        }
        assert_eq!(
            fs::read_to_string(tools.join("fixture-pr-created")).unwrap(),
            created
        );
    }

    #[test]
    fn readiness_refuses_damaged_exact_head_evidence_and_resolves_family_aliases() {
        let (root, mut actions, head) = setup();
        actions.host.python_src = Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
        let review = root.path().join("runs/run-high/record.json");
        let row = json!({"run_id":"run-high","role":"review","head_sha":head,
            "status":"completed","served_family":"gpt","exit_code":0,
            "stdout_tail":"HIGH src/lib.rs:1 missing check\nVERDICT: REQUEST_CHANGES"});
        crate::late_review::save_pending(&review, &row).unwrap();
        actions.accepted_vote(&head).unwrap();
        let mut row = row;
        row["served_family"] = json!("anthropic");
        crate::late_review::save_pending(&review, &row).unwrap();
        assert!(actions
            .accepted_vote(&head)
            .unwrap_err()
            .contains("names a HIGH"));
        fs::write(&review, format!("{{\"head_sha\":\"{head}\",\"role\":")).unwrap();
        assert!(actions
            .accepted_vote(&head)
            .unwrap_err()
            .contains("unreadable"));
    }

    #[test]
    fn the_hand_over_is_stored_once() {
        let (root, mut actions, head) = setup();
        actions.claim(&["demo:ONE".into()]).unwrap();
        let evidence = LandingCi::Workflow {
            run: 19,
            attempt: 2,
        };
        actions.write_handover(&head, 7, &evidence).unwrap();
        let saved = chain_record::read::<Landing>(root.path(), "run-fixture")
            .unwrap()
            .unwrap();
        actions.write_handover(&head, 7, &evidence).unwrap();
        assert_eq!(
            chain_record::read::<Landing>(root.path(), "run-fixture").unwrap(),
            Some(saved.clone())
        );
        assert_eq!(saved.detail.number, 7);
        assert_eq!(saved.detail.ci, Some(evidence));
        assert!(actions
            .write_handover(
                &head,
                7,
                &LandingCi::Workflow {
                    run: 19,
                    attempt: 3
                }
            )
            .unwrap_err()
            .contains("different handover"));
    }

    /// A failed handover can retry with the same exact CI attempt and publish once.
    #[test]
    fn native_batch_exact_attempt_and_idempotent_handover() {
        let (root, mut actions, head) = setup();
        actions.claim(&["demo:ONE".into()]).unwrap();
        assert!(actions
            .ci_class(&"0".repeat(40), 7)
            .unwrap_err()
            .contains("head"));
        let ci = actions.ci_class(&head, 7).unwrap();
        assert_eq!(
            ci.evidence,
            LandingCi::Workflow {
                run: 19,
                attempt: 2
            }
        );

        let path = root.path().join("runs/run-fixture/chain/landing.json");
        fs::create_dir(&path).unwrap();
        assert!(actions.handover(&head, 7, &ci.evidence).is_err());
        fs::remove_dir(&path).unwrap();
        assert_eq!(actions.handover(&head, 7, &ci.evidence).unwrap().pr, 7);
        let bytes = fs::read(&path).unwrap();
        assert_eq!(actions.handover(&head, 7, &ci.evidence).unwrap().pr, 7);
        assert_eq!(fs::read(path).unwrap(), bytes);
        let receipt: Receipt<Landing> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(receipt.common.repository, "demo/repo");
        assert_eq!(receipt.common.batch_id, "run-fixture");
        assert_eq!(receipt.common.attempt, 1);
        assert_eq!(receipt.detail.reviewed_head, head);
        assert_eq!(receipt.detail.number, 7);
        assert_eq!(receipt.detail.ci, Some(ci.evidence));
    }

    #[test]
    fn restart_after_the_handover_receipt_accepts_an_already_merged_pull() {
        let (root, mut actions, head) = setup();
        actions.claim(&["demo:ONE".into()]).unwrap();
        let evidence = LandingCi::Workflow {
            run: 19,
            attempt: 2,
        };
        actions.green = Some((head.clone(), 7, evidence.clone()));
        actions.handover(&head, 7, &evidence).unwrap();
        let pull = root.path().join("tools/fixture-pull.json");
        let mut closed: Value = serde_json::from_slice(&fs::read(&pull).unwrap()).unwrap();
        closed["state"] = json!("closed");
        closed["merged"] = json!(true);
        fs::write(pull, closed.to_string()).unwrap();
        actions.claim = None;
        assert_eq!(actions.handover(&head, 7, &evidence).unwrap().pr, 7);
    }

    #[test]
    fn ci_evidence_matches_the_required_check_in_the_exact_attempt() {
        let (root, mut actions, head) = setup();
        let file = root.path().join("tools/fixture-workflow.json");
        let mut workflows: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let matching = workflows["workflow_runs"][0].clone();
        for (id, suite, status) in [
            (20, 11, "completed"),
            (21, 12, "completed"),
            (22, 13, "in_progress"),
        ] {
            let mut unrelated = matching.clone();
            unrelated["id"] = json!(id);
            unrelated["check_suite_id"] = json!(suite);
            unrelated["run_attempt"] = json!(4);
            unrelated["status"] = json!(status);
            workflows["workflow_runs"]
                .as_array_mut()
                .unwrap()
                .push(unrelated);
        }
        fs::write(file, workflows.to_string()).unwrap();
        let result = actions
            .read_ci_until(&head, 7, Instant::now() + Duration::from_secs(5))
            .unwrap();
        assert_eq!(
            result.evidence,
            LandingCi::Workflow {
                run: 19,
                attempt: 2
            }
        );
    }

    #[test]
    fn ci_evidence_can_come_from_a_push_workflow() {
        let (root, mut actions, head) = setup();
        let file = root.path().join("tools/fixture-workflow.json");
        let mut workflows: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        workflows["workflow_runs"][0]["event"] = json!("push");
        workflows["workflow_runs"][0]["pull_requests"] = Value::Null;
        fs::write(file, workflows.to_string()).unwrap();
        fs::write(root.path().join("tools/fixture-push-workflow"), "").unwrap();
        let result = actions
            .read_ci_until(&head, 7, Instant::now() + Duration::from_secs(5))
            .unwrap();
        assert_eq!(
            result.evidence,
            LandingCi::Workflow {
                run: 19,
                attempt: 2
            }
        );
    }

    #[test]
    fn external_required_check_red_finishes_without_an_actions_job() {
        let (root, mut actions, head) = setup();
        let tools = root.path().join("tools");
        fs::write(
            tools.join("fixture-workflow.json"),
            r#"{"workflow_runs":[]}"#,
        )
        .unwrap();
        fs::write(tools.join("fixture-checks.json"), json!({"check_runs":[{
            "head_sha":head,"id":61,"name":"ci-gate","app":{"id":1},"status":"completed","conclusion":"failure"
        }]}).to_string()).unwrap();
        let result = actions
            .read_ci_until(&head, 7, Instant::now() + Duration::from_secs(2))
            .unwrap();
        assert!(matches!(result.classification, Classification::Red));
        assert_eq!(serde_json::to_value(result).unwrap()["checks"][0]["id"], 61);
    }

    #[test]
    fn required_commit_status_red_finishes_without_an_actions_job() {
        let (root, mut actions, head) = setup();
        let tools = root.path().join("tools");
        fs::write(
            tools.join("fixture-workflow.json"),
            r#"{"workflow_runs":[]}"#,
        )
        .unwrap();
        fs::write(tools.join("fixture-checks.json"), r#"{"check_runs":[]}"#).unwrap();
        fs::write(
            tools.join("fixture-statuses.json"),
            r#"[{"id":62,"context":"ci-gate","state":"failure"}]"#,
        )
        .unwrap();
        let result = actions
            .read_ci_until(&head, 7, Instant::now() + Duration::from_secs(2))
            .unwrap();
        assert!(matches!(result.classification, Classification::Red));
        assert_eq!(
            serde_json::to_value(result).unwrap()["checks"][0]["source"],
            "commit_status"
        );
    }

    #[test]
    fn required_commit_status_green_reaches_handover_without_an_actions_job() {
        let (root, mut actions, head) = setup();
        let tools = root.path().join("tools");
        fs::write(
            tools.join("fixture-workflow.json"),
            r#"{"workflow_runs":[]}"#,
        )
        .unwrap();
        fs::write(tools.join("fixture-checks.json"), r#"{"check_runs":[]}"#).unwrap();
        fs::write(
            tools.join("fixture-statuses.json"),
            r#"[{"id":62,"context":"ci-gate","state":"success"}]"#,
        )
        .unwrap();
        actions.claim(&["demo:ONE".into()]).unwrap();
        let result = actions.ci_class(&head, 7).unwrap();
        assert!(matches!(result.classification, Classification::Green));
        actions.handover(&head, 7, &result.evidence).unwrap();
        let saved = chain_record::read::<Landing>(root.path(), "run-fixture")
            .unwrap()
            .unwrap();
        assert_eq!(saved.detail.ci, Some(result.evidence));
    }
}
