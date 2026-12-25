//! Replays of the step that hands out the pool.
use super::expressions::evaluate;
use crate::bindings::git;
use crate::toolchain::quoted;
use crate::{step_named, steps, workflow};
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

const RESOLVE: &str = "Resolve the merge-queue runner jobs";
const PROGRAM: &str = env!("CARGO_BIN_EXE_plangraph");

pub(super) fn executable(dir: &Path, name: &str, text: &str) {
    write_ready_script(dir, name, &format!("#!/bin/sh\n{text}\n"));
}

/// Run one step script the way Actions does, with only the given environment; returns its standard output.
pub(super) fn replay(script: &str, cwd: &Path, env: &[(&str, &str)]) -> String {
    let out = Command::new("bash")
        .args(["-e", "-c", script])
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().copied())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// The script of a step, its own or the one it hands to the bounded step.
pub(super) fn script(job: &str, name: &str) -> String {
    let wf = workflow();
    let step = step_named(&wf["jobs"][job], name).unwrap_or_else(|| panic!("{job}: {name}"));
    let script = step["run"].as_str().or(step["with"]["command"].as_str());
    script.unwrap().to_owned()
}

pub(super) fn position(job: &Value, found: impl Fn(&Value) -> bool) -> usize {
    steps(job).iter().position(|step| found(step)).unwrap()
}

/// The `NAME=value` lines a step appended to its environment or output file.
pub(super) fn assignments(file: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(|line| line.split_once('=').unwrap())
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// The hand-out holds the token while the job has run base code only, so it reads no output of the selection.
#[test]
fn queue_hand_out_runs_before_any_checkout_code() {
    let wf = workflow();
    let select = &wf["jobs"]["select"];
    let at = position(select, |step| step["id"] == "spike-runner");
    let before: Vec<_> = steps(select)[..at]
        .iter()
        .map(|step| step["id"].as_str().or(step["uses"].as_str()).unwrap())
        .collect();
    assert_eq!(
        before,
        [
            "actions/checkout@v4",
            "docs-only",
            "base-policy",
            "hand-over",
            "report-hand-over",
        ]
    );
    let step = step_named(select, RESOLVE).unwrap();
    assert_eq!(
        step["if"],
        "github.event_name == 'merge_group' && steps.docs-only.outputs.head == ''"
    );
    assert_eq!(
        step["env"],
        json!({
            "GH_TOKEN": "${{ github.token }}",
            "CI_SELF_HOSTED": "${{ vars.CI_SELF_HOSTED }}",
            "CI_QUEUE_LINUX_POOL": "${{ vars.CI_QUEUE_LINUX_POOL }}",
            "CI_QUEUE_PYTEST": "true",
            "CI_QUEUE_PYTEST_POSTGRES": "true",
            "CI_QUEUE_RUST": "true",
            "CI_QUEUE_RUST_SPIKE": "true",
        })
    );
    assert_eq!(
        select["outputs"]["queue-linux-runner"],
        "${{ steps.spike-runner.outputs.label }}"
    );
    assert_eq!(
        select["outputs"]["queue-linux-jobs"],
        "${{ steps.spike-runner.outputs.jobs }}"
    );
    // The permissions are those the job already had.
    assert_eq!(
        select["permissions"],
        json!({"actions": "read", "contents": "read", "pull-requests": "read", "statuses": "read"})
    );
    // The jobs of the workflow that the program knows, and the shards it must not place.
    let shards = &wf["jobs"]["rust-test"];
    assert_eq!(shards["strategy"]["matrix"]["shard"], json!([1, 2, 3]));
    for field in [&shards["runs-on"], &shards["env"]["CI_SELF_HOSTED_RUN"]] {
        let field = field.as_str().unwrap();
        assert!(
            !field.contains("queue-linux"),
            "{}: {field}",
            super::NO_SHARD
        );
    }
    assert_eq!(
        shards["if"],
        "needs.select.outputs.rust == 'true' && needs.select.outputs.affected != 'true'"
    );
    assert_eq!(
        wf["jobs"]["rust"]["if"],
        "needs.select.outputs.rust == 'true'"
    );
    assert_eq!(
        wf["jobs"]["rust-spike"]["if"],
        "needs.select.outputs.rust-spike == 'true'"
    );
}

/// A queue candidate of PR 7 in a new repository: the base, the PR head and the merge commit.
fn candidate(repo: &Path) -> [String; 3] {
    fs::create_dir(repo).unwrap();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let base = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-q", "-b", "pr"]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", "change"]);
    let change = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-q", "main"]);
    git(repo, &["merge", "-q", "--no-ff", "-m", "queue", "pr"]);
    [base, change, git(repo, &["rev-parse", "HEAD"])]
}

const HOSTED: &str = "label=ubuntu-24.04\njobs=\n";

/// The step's constants; its expressions are the event's and the repository's.
fn constants() -> Vec<(String, String)> {
    let wf = workflow();
    let step = step_named(&wf["jobs"]["select"], RESOLVE).unwrap();
    let env = step["env"].as_object().unwrap().iter();
    env.map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()))
        .filter(|(_, value)| !value.starts_with("${{"))
        .collect()
}

/// The base program answers with `program`; returns the two outputs the step wrote.
fn hand_out(program: Option<&str>) -> String {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let output = dir.join("output");
    let event = dir.join("event.json");
    let base = dir.join("plangraph");
    let mut env = vec![
        ("PATH", "/usr/bin:/bin"),
        ("GITHUB_OUTPUT", output.to_str().unwrap()),
        ("GITHUB_EVENT_PATH", event.to_str().unwrap()),
    ];
    let constants = constants();
    env.extend(constants.iter().map(|(n, v)| (n.as_str(), v.as_str())));
    if let Some(program) = program {
        executable(dir, "plangraph", program);
        env.push(("CI_BASE_POLICY", base.to_str().unwrap()));
    }
    replay(&script("select", RESOLVE), dir, &env);
    fs::read_to_string(&output).unwrap()
}

#[test]
fn queue_hand_out_step_writes_the_validated_answer() {
    let answer = r#"[ "$1 $2" = "runner select-jobs" ] || exit 9
echo 'plangraph-queue-linux rust rust-spike'"#;
    assert_eq!(
        hand_out(Some(answer)),
        "label=plangraph-queue-linux\njobs=rust rust-spike\n"
    );
    // Every word of the hand-out passes the step, or its job would never reach the pool.
    let all = format!("echo 'plangraph-queue-linux {}'", super::ALL);
    assert_eq!(
        hand_out(Some(&all)),
        format!("label=plangraph-queue-linux\njobs={}\n", super::ALL)
    );
    assert_eq!(hand_out(None), HOSTED);
    for bad in [
        "echo ubuntu-24.04",
        "echo plangraph-queue-linux",
        "echo 'plangraph-queue-linux rust-test-1'",
        "echo 'plangraph-queue-linux rust rust-test-3'",
        "echo 'plangraph-queue-linux postgres-fixtures'",
        "echo 'plangraph-queue-linux helpers'",
        "echo 'plangraph-queue-linux rust '",
        "echo 'self-hosted rust'",
        r#"echo '["plangraph-queue-linux"] rust'"#,
        "printf 'plangraph-queue-linux rust\\nlabel=self-hosted\\n'",
        "echo 'plangraph-queue-linux rust'; exit 1",
        // The status `timeout` reports for a program that did not answer in time.
        "echo 'plangraph-queue-linux rust'; exit 124",
        "exit 0",
        r#"[ "$2" = select-pool ] && echo plangraph-queue-linux"#,
    ] {
        assert_eq!(hand_out(Some(bad)), HOSTED, "{bad}");
    }
}

/// A base program that still reads what the selection chose gets the constants of a full run.
#[test]
fn queue_base_that_reads_the_selection_admits_as_well() {
    let reading = r#"[ "$CI_QUEUE_RUST $CI_QUEUE_RUST_SPIKE" = "true true" ] || { echo ubuntu-24.04; exit 0; }
echo 'plangraph-queue-linux rust rust-spike'"#;
    assert_eq!(
        hand_out(Some(reading)),
        "label=plangraph-queue-linux\njobs=rust rust-spike\n"
    );
}

/// In the merge run that brings in the new subcommand, the base program knows only `select-pool`.
#[test]
fn queue_old_base_program_keeps_only_the_spike_on_the_pool() {
    let old = |label: &str| {
        format!(r#"case "$2" in select-pool) echo {label} ;; *) echo "usage" >&2; exit 2 ;; esac"#)
    };
    assert_eq!(
        hand_out(Some(&old("plangraph-queue-linux"))),
        "label=plangraph-queue-linux\njobs=rust-spike\n"
    );
    assert_eq!(hand_out(Some(&old("ubuntu-24.04"))), HOSTED);
    assert_eq!(hand_out(Some("exit 2")), HOSTED);
}

/// Replay the hand-out with the real program as the base program, for a queue candidate and a `gh` that
/// serves its pull request and the listings: two enrolled runners and one other run with `jobs`.
fn real_hand_out(first_online: bool, stated_runs: u64, jobs: Value) -> String {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let repo = dir.join("repo");
    let [base, change, head] = candidate(&repo);
    let branch = "refs/heads/gh-readonly-queue/main/pr-7-x";
    let count = jobs.as_array().unwrap().len();
    for (name, body) in [
        (
            "pull",
            json!({"number": 7, "state": "open", "head": {"sha": change, "repo": {"id": 123}},
                "base": {"ref": "main", "repo": {"id": 123}}}),
        ),
        ("queued", json!({"total_count": 0, "workflow_runs": []})),
        (
            "running",
            json!({"total_count": stated_runs, "workflow_runs": [{"id": 5}, {"id": 9}]}),
        ),
        ("jobs", json!({"total_count": count, "jobs": jobs})),
        (
            "event",
            json!({"action": "checks_requested", "repository": {"id": 123}, "merge_group": {
                "base_sha": base, "head_sha": head, "head_ref": branch, "base_ref": "refs/heads/main"}}),
        ),
    ] {
        fs::write(dir.join(format!("{name}.json")), body.to_string()).unwrap();
    }
    let served = [
        ("pulls/7", "pull"),
        ("actions/runs?status=queued&per_page=100", "queued"),
        ("actions/runs?status=in_progress&per_page=100", "running"),
        ("actions/runs/9/jobs?filter=latest&per_page=100", "jobs"),
    ]
    .map(|(path, name)| {
        let body = quoted(&dir.join(format!("{name}.json")));
        format!("'repos/fixture/project/{path}') cat {body} ;;")
    });
    executable(
        dir,
        "gh",
        &format!(
            "for last; do :; done\ncase \"$last\" in\n{}\n*) exit 1 ;;\nesac",
            served.join("\n")
        ),
    );
    let now = chrono::Utc::now().timestamp();
    let pool = json!({"canary_version": 2, "repository_id": 123, "label": "plangraph-queue-test",
        "observed_at": now - 1, "expires_at": now + 899, "runners": [
            {"id": 1, "online": first_online, "canary_job_id": 11},
            {"id": 2, "online": true, "canary_job_id": 12},
            {"id": 3, "online": true, "canary_job_id": 13}]})
    .to_string();
    let output = dir.join("output");
    let event = dir.join("event.json");
    let constants = constants();
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let mut env: Vec<_> = constants
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    env.extend([
        ("PATH", path.as_str()),
        ("CI_BASE_POLICY", PROGRAM),
        ("HOME", dir.to_str().unwrap()),
        ("CI_SELF_HOSTED", "1"),
        ("CI_QUEUE_LINUX_POOL", &pool),
        ("GITHUB_OUTPUT", output.to_str().unwrap()),
        ("GITHUB_EVENT_PATH", event.to_str().unwrap()),
        ("GITHUB_EVENT_NAME", "merge_group"),
        ("GITHUB_REPOSITORY", "fixture/project"),
        ("GITHUB_REPOSITORY_ID", "123"),
        ("GITHUB_RUN_ID", "5"),
        ("GITHUB_RUN_ATTEMPT", "1"),
        ("GITHUB_SHA", &head),
        ("GITHUB_REF", branch),
    ]);
    replay(&script("select", RESOLVE), &repo, &env);
    fs::read_to_string(output).unwrap()
}

#[test]
fn queue_real_hand_out_admits_jobs_on_the_pool_label() {
    assert_eq!(
        real_hand_out(true, 2, json!([])),
        "label=plangraph-queue-test\njobs=postgres-fixtures-build helper rust\n"
    );
    // A listing that holds fewer runs than it states may omit a busy one.
    assert_eq!(real_hand_out(true, 3, json!([])), HOSTED);
}

#[test]
fn queue_real_hand_out_uses_the_idle_runner_beside_an_offline_busy_one() {
    let held = json!([{"id": 31, "status": "in_progress", "labels": ["plangraph-queue-test"],
        "runner_id": 1}]);
    assert_eq!(
        real_hand_out(false, 2, held),
        "label=plangraph-queue-test\njobs=postgres-fixtures-build helper\n"
    );
}

/// The hand-out runs before the selection, so it tells the program every suite that a full merge run
/// selects, and each pool job starts under that selection.
#[test]
fn queue_hand_out_names_the_suites_a_merge_run_selects() {
    let workflow_file = workflow();
    let steps = workflow_file["jobs"]["select"]["steps"].as_array().unwrap();
    let place = |name: &str| steps.iter().position(|step| step["name"] == name).unwrap();
    assert!(place("Resolve the merge-queue runner jobs") < place("Select test suites"));
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let [base, _, head] = candidate(&repo);
    let out = Command::new(PROGRAM)
        .args(["ci", "select", "--full", "--event", "merge_group"])
        .args(["--base", &base, "--head", &head])
        .current_dir(&repo)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", temp.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let report = String::from_utf8(out.stdout).unwrap();
    let selected: BTreeMap<_, _> = report.lines().filter_map(|l| l.split_once('=')).collect();
    assert_ne!(selected.get("affected"), Some(&"true"), "{report}");
    for (name, value) in constants() {
        let suite = name.strip_prefix("CI_QUEUE_").unwrap();
        let suite = suite.to_lowercase().replace('_', "-");
        assert_eq!(selected[suite.as_str()], value, "{name}: {report}");
    }
    let mut context: BTreeMap<String, String> = selected
        .iter()
        .map(|(name, value)| (format!("needs.select.outputs.{name}"), value.to_string()))
        .collect();
    for (name, value) in [
        ("github.event_name", "merge_group"),
        ("github.run_attempt", "1"),
        ("needs.select.outputs.queue-linux-jobs", super::ALL),
        (
            "needs.select.outputs.queue-linux-runner",
            "plangraph-queue-linux",
        ),
    ] {
        context.insert(name.to_owned(), value.to_owned());
    }
    let wf = workflow();
    for job in super::ALL.split(' ') {
        let condition = wf["jobs"][job]["if"].as_str().unwrap();
        let starts = evaluate(&format!("${{{{ {condition} }}}}"), &context).truthy();
        assert!(starts, "{job}: {condition}");
    }
}
