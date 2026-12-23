//! A checkout, a stored review state and a fake forge for `landing arm-pr`.
use super::test_python;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

pub const CLAUDE: &str = "Writer: claude-sonnet-5-5 session_fixture";

const FORGE: &str = r#"#!/bin/sh
S="$(dirname "$0")/.."
case "$*" in
  *enqueuePullRequest*)
    printf '%s\n' "$*" >> "$S/mutations"
    : > "$S/queued"
    if [ -e "$S/lose" ]; then exit 1; fi
    echo '{"data":{"enqueuePullRequest":{"mergeQueueEntry":{"id":"entry"}}}}' ;;
  *isInMergeQueue*)
    q=false
    if [ -e "$S/queued" ]; then q=true; fi
    printf '{"data":{"repository":{"pullRequest":{"isInMergeQueue":%s,"headRefOid":"%s"}}}}\n' "$q" "$(cat "$S/live_head")" ;;
  *required_status_checks*) cat "$S/required.json" ;;
  *check-runs*) cat "$S/checks.json" ;;
  *workflows/tests.yml/runs*) cat "$S/runs.json" ;;
  *attempts/1/jobs*) n="${*#*actions/runs/}"; cat "$S/jobs-${n%%/*}.json" ;;
  *pulls/7*) cat "$S/pull.json" ;;
  *) exit 1 ;;
esac
"#;

pub struct World {
    pub root: tempfile::TempDir,
    pub base: String,
    pub head: String,
}

impl World {
    /// A pull request with one commit carrying `trailers`, green checks and no review.
    pub fn new(trailers: &str) -> Self {
        Self::touching("src.txt", trailers)
    }

    /// The same pull request, changing `path`.
    pub fn touching(path: &str, trailers: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        fs::create_dir_all(repo.join("tools")).unwrap();
        fs::create_dir_all(root.path().join("bin")).unwrap();
        fs::create_dir_all(root.path().join("reviews")).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/owner/demo.git",
            ],
        );
        fs::write(
            repo.join("tools/ci_commit_gate.py"),
            "GATE_PATHS = (\n    'tools/ci_commit_gate.py*',\n)\n",
        )
        .unwrap();
        commit(&repo, "base");
        let base = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-q", "-b", "topic"]);
        let file = repo.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "change\n").unwrap();
        commit(&repo, &format!("change\n\n{trailers}"));
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let world = Self { root, base, head };
        pg_worker_core::executable_test_support::write_private_executable(
            world.path("bin/gh"),
            FORGE,
        );
        world.publish(&world.head);
        world.write(
            "required.json",
            &json!({"checks":[{"context":"tests","app_id":15}],"contexts":["tests"]}),
        );
        world.checks(15, "success");
        world
    }

    /// Make `head` the live head of pull request 7.
    pub fn publish(&self, head: &str) {
        fs::write(self.path("live_head"), head).unwrap();
        self.write(
            "pull.json",
            &json!({"number":7,"node_id":"PR_fixture","state":"open","draft":false,
                "head":{"sha":head,"ref":"topic","repo":{"full_name":"owner/demo"}},
                "base":{"ref":"main","sha":self.base}}),
        );
    }

    /// Set the one required check of the head, from `app` with `conclusion`.
    pub fn checks(&self, app: u64, conclusion: &str) {
        self.write(
            "checks.json",
            &json!({"check_runs":[{"head_sha":self.head,"name":"tests","app":{"id":app},
                "status":"completed","conclusion":conclusion,
                "completed_at":"2026-12-23T00:00:00Z"}]}),
        );
    }

    /// A file of this world.
    pub fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// Write a JSON answer of the fake forge.
    pub fn write(&self, name: &str, value: &Value) {
        fs::write(self.path(name), value.to_string()).unwrap();
    }

    /// The checkout with the pull request.
    pub fn repo(&self) -> PathBuf {
        self.path("repo")
    }

    /// Seal a supervised GPT review of `base..head` as the spawner stores it.
    pub fn review(&self, run: &str, review: Review) {
        let dir = self.path("state/runs").join(run);
        fs::create_dir_all(&dir).unwrap();
        let artifact = json!({"version":1,"run_id":run,"attempt":1,"repository":"demo",
            "item_keys":[review.key],"base":review.base,"head":review.head,"part":null,
            "witness":{"family":review.family},"verdict":review.verdict})
        .to_string();
        fs::write(dir.join("checked-review-1.json"), &artifact).unwrap();
        let record = json!({"run_id":run,"role":"review","status":"completed",
            "head_sha":review.head,"effort_decision":"D-6804","served_family":review.family,
            "given_writer_families":["claude"],
            "chosen_leg":{"id":"codex-gpt-6.2-sol-high","family":review.family,"effort":"high"},
            "checked_review_result":{"version":1,"attempt":1,
                "artifact_digest":format!("{:x}", Sha256::digest(artifact.as_bytes()))}});
        fs::write(dir.join("record.json"), record.to_string()).unwrap();
    }

    /// The review that satisfies the pull request as built.
    pub fn passing(&self) -> Review {
        Review {
            base: self.base.clone(),
            head: self.head.clone(),
            key: "demo:A",
            family: "gpt",
            verdict: "PASS",
        }
    }

    /// Remove every stored review.
    pub fn forget_reviews(&self) {
        let _ = fs::remove_dir_all(self.path("state"));
    }

    /// Give published main the Tests workflow, which puts the branch under the earlier-red rule.
    pub fn tests_workflow(&self) {
        let repo = self.repo();
        git(&repo, &["checkout", "-q", "-b", "published", &self.base]);
        fs::create_dir_all(repo.join(".github/workflows")).unwrap();
        fs::write(repo.join(".github/workflows/tests.yml"), "name: Tests\n").unwrap();
        commit(&repo, "workflow");
        git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&repo, &["checkout", "-q", "topic"]);
    }

    /// Set the branch's Tests runs, newest first, each with its conclusion and failed job count.
    pub fn history(&self, runs: &[(u64, &str, u64)]) {
        let rows: Vec<Value> = runs
            .iter()
            .map(|(id, conclusion, jobs)| {
                let jobs: Vec<Value> = (0..*jobs)
                    .map(|n| {
                        json!({"id":id * 100 + n,"run_id":id,"run_attempt":1,
                            "name":"rust","conclusion":"failure","steps":[]})
                    })
                    .collect();
                self.write(
                    &format!("jobs-{id}.json"),
                    &json!({"total_count":jobs.len(),"jobs":jobs}),
                );
                json!({"id":id,"run_attempt":1,"head_sha":"c".repeat(40),"head_branch":"topic",
                    "head_repository":{"full_name":"owner/demo"},"event":"pull_request",
                    "display_title":"Tests: fixture","status":"completed",
                    "conclusion":conclusion})
            })
            .collect();
        self.write("runs.json", &json!({ "workflow_runs": rows }));
    }

    /// Run the CLI against the fake forge and this world's review state.
    pub fn plangraph(&self, args: &[&str]) -> Output {
        let python = test_python::command();
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        test_python::copy_command_env(&python, &mut command);
        let path = python
            .get_envs()
            .find(|(name, _)| *name == "PATH")
            .and_then(|(_, value)| value)
            .unwrap();
        let mut search = vec![self.path("bin")];
        search.extend(std::env::split_paths(path));
        command
            .env("PATH", std::env::join_paths(search).unwrap())
            .env("PG_SPAWND_PYTHON", python.get_program())
            .env("PLANGRAPH_STATE_DIR", self.path("state"))
            .env_remove("PLANGRAPH_ROUTE_POLICY")
            .current_dir(self.repo())
            .args(args)
            .output()
            .unwrap()
    }

    /// Run `plangraph landing arm-pr` for pull request 7 at `head`.
    pub fn arm(&self, head: &str, extra: &[&str]) -> (i32, Value) {
        let repo = self.repo();
        let mut args = vec![
            "landing",
            "arm-pr",
            repo.to_str().unwrap(),
            "7",
            "--head",
            head,
        ];
        args.extend_from_slice(extra);
        let output = self.plangraph(&args);
        let report = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("no report: {}", String::from_utf8_lossy(&output.stderr)));
        (output.status.code().unwrap(), report)
    }

    /// The queue requests the fake forge received.
    pub fn mutations(&self) -> Vec<String> {
        fs::read_to_string(self.path("mutations"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("enqueuePullRequest"))
            .map(str::to_owned)
            .collect()
    }
}

pub struct Review {
    pub base: String,
    pub head: String,
    pub key: &'static str,
    pub family: &'static str,
    pub verdict: &'static str,
}

/// Commit everything in the fixture checkout.
pub fn commit(repo: &Path, message: &str) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", message]);
}

/// Run git in the fixture checkout and return its output.
pub fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=f@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
