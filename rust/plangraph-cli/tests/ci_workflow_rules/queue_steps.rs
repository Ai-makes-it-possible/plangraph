//! Replays of the steps that hand out the pool and keep a pool run to itself.
use crate::bindings::git;
use crate::{load, step_named, steps, workflow};
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

const RESOLVE: &str = "Resolve the merge-queue runner jobs";
const SELECT: &str = "Select test suites";
const ISOLATION: &str = "Pool run isolation";
const NAMESPACE: &str = "Set up Rust archive namespace";
const PROGRAM: &str = env!("CARGO_BIN_EXE_plangraph");

fn executable(dir: &Path, name: &str, text: &str) {
    write_ready_script(dir, name, &format!("#!/bin/sh\n{text}\n"));
}

/// Run one step script the way Actions does, with only the given environment; returns its standard output.
fn replay(script: &str, cwd: &Path, env: &[(&str, &str)]) -> String {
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

fn script(job: &str, name: &str) -> String {
    let wf = workflow();
    let step = step_named(&wf["jobs"][job], name).unwrap_or_else(|| panic!("{job}: {name}"));
    step["run"].as_str().unwrap().to_owned()
}

fn position(job: &Value, found: impl Fn(&Value) -> bool) -> usize {
    steps(job).iter().position(|step| found(step)).unwrap()
}

/// The `NAME=value` lines a step appended to its environment or output file.
fn assignments(file: &Path) -> BTreeMap<String, String> {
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
            "actions/upload-artifact@v4",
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
    // The jobs the program knows are the jobs of the workflow.
    let shards = &wf["jobs"]["rust-test"];
    assert_eq!(shards["strategy"]["matrix"]["shard"], json!([1, 2, 3]));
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

/// The premise of the hand-out: a merge-group run starts every pool job, whatever it changed.
#[test]
fn queue_merge_group_selection_starts_every_pool_job() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let repo = dir.join("repo");
    let [base, _, head] = candidate(&repo);
    // `cargo run ... -- ARGS` runs the program of this build.
    executable(
        dir,
        "cargo",
        &format!(r#"while [ "$1" != -- ]; do shift; done; shift; exec '{PROGRAM}' "$@""#),
    );
    let output = dir.join("output");
    replay(
        &script("select", SELECT).replace("${{ github.event_name }}", "merge_group"),
        &repo,
        &[
            ("PATH", &format!("{}:/usr/bin:/bin", dir.display())),
            ("GITHUB_OUTPUT", output.to_str().unwrap()),
            ("BASE_SHA", &base),
            ("HEAD_SHA", &head),
            ("REUSE_FULL", "false"),
        ],
    );
    let selected = assignments(&output);
    assert_eq!(selected["rust"], "true");
    assert_eq!(selected["rust-spike"], "true");
    assert!(!selected.contains_key("affected"), "{selected:?}");
}

const HOSTED: &str = "label=ubuntu-24.04\njobs=\n";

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
echo 'plangraph-queue-linux rust rust-test-1'"#;
    assert_eq!(
        hand_out(Some(answer)),
        "label=plangraph-queue-linux\njobs=rust rust-test-1\n"
    );
    assert_eq!(hand_out(None), HOSTED);
    for bad in [
        "echo ubuntu-24.04",
        "echo plangraph-queue-linux",
        "echo 'plangraph-queue-linux rust-test-4'",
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
        format!(
            "'repos/fixture/project/{path}') cat '{}/{name}.json' ;;",
            dir.display()
        )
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
    let pool = json!({"repository_id": 123, "label": "plangraph-queue-test",
        "observed_at": now - 1, "expires_at": now + 899, "runners": [
            {"id": 1, "online": first_online, "canary_job_id": 11},
            {"id": 2, "online": true, "canary_job_id": 12}]})
    .to_string();
    let output = dir.join("output");
    let event = dir.join("event.json");
    replay(
        &script("select", RESOLVE),
        &repo,
        &[
            ("PATH", &format!("{}:/usr/bin:/bin", dir.display())),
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
        ],
    );
    fs::read_to_string(output).unwrap()
}

#[test]
fn queue_real_hand_out_admits_jobs_on_the_pool_label() {
    assert_eq!(
        real_hand_out(true, 2, json!([])),
        "label=plangraph-queue-test\njobs=rust rust-test-1\n"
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
        "label=plangraph-queue-test\njobs=rust\n"
    );
}

/// A pool run builds, fetches and installs inside its own folder under RUNNER_TEMP.
#[test]
fn queue_pool_runs_keep_cargo_and_python_state_to_the_run() {
    let wf = workflow();
    let mut scripts = vec![];
    for id in ["rust", "rust-test", "rust-spike"] {
        let job = &wf["jobs"][id];
        let step = step_named(job, ISOLATION).unwrap_or_else(|| panic!("{id}"));
        assert_eq!(
            step["if"],
            "github.event_name == 'merge_group' && env.CI_SELF_HOSTED_RUN == '1'"
        );
        scripts.push(step["run"].as_str().unwrap().to_owned());
        let at = position(job, |step| step["name"] == ISOLATION);
        // Only the checkout, the system packages and the toolchain come first.
        for earlier in &steps(job)[..at] {
            let uses = earlier["uses"].as_str().unwrap_or_default();
            assert!(
                uses.starts_with("actions/checkout@")
                    || uses == "./.github/actions/setup-rust"
                    || earlier["name"] == "Install protobuf compiler"
                    || earlier["name"] == "Hosted cargo build settings"
                    || earlier["name"] == "Self-hosted cargo build settings",
                "{id}: {earlier}"
            );
        }
        for step in steps(job) {
            if step["uses"]
                .as_str()
                .is_some_and(|uses| uses.contains("cache"))
            {
                // The pool test must be a term the whole condition requires, not one branch of it.
                let condition = step["if"].as_str().unwrap_or_default();
                let bare = condition.trim_start_matches("${{").trim_end_matches("}}");
                assert!(
                    !bare.contains("||")
                        && bare
                            .split("&&")
                            .any(|term| term.trim() == "env.CI_SELF_HOSTED_RUN != '1'"),
                    "{id}: {step}"
                );
            }
        }
    }
    assert!(scripts.windows(2).all(|pair| pair[0] == pair[1]));

    let temp = tempfile::tempdir().unwrap();
    let written = |name: &str| {
        let env = temp.path().join(name);
        replay(
            &scripts[0],
            temp.path(),
            &[
                ("PATH", "/usr/bin:/bin"),
                ("RUNNER_TEMP", temp.path().to_str().unwrap()),
                ("GITHUB_ENV", env.to_str().unwrap()),
            ],
        );
        assignments(&env)
    };
    let (first, second) = (written("first"), written("second"));
    for name in ["CARGO_HOME", "PIP_CACHE_DIR", "PYTHONUSERBASE"] {
        let folder = Path::new(&first[name]);
        assert!(folder.starts_with(temp.path()), "{name}");
        assert_ne!(first[name], second[name], "{name}");
    }
    assert_eq!(first["RUSTC_WRAPPER"], "");
    assert_eq!(first["CARGO_INCREMENTAL"], "0");

    let nextest = load(".github/actions/setup-nextest/action.yml");
    let caches: Vec<_> = steps(&nextest["runs"])
        .into_iter()
        .filter(|step| {
            step["uses"]
                .as_str()
                .is_some_and(|uses| uses.starts_with("actions/cache"))
        })
        .collect();
    assert_eq!(caches.len(), 1);
    assert_eq!(
        caches[0]["if"],
        "github.event_name != 'merge_group' || env.CI_SELF_HOSTED_RUN != '1'"
    );
}

/// The archive is built in `rust` and run by shards that may be on another computer: `env!("CARGO")` must
/// name the same file in both.
#[test]
fn queue_archive_namespace_gives_the_toolchain_one_path() {
    for (job, users) in [
        ("rust", &["cargo nextest archive"][..]),
        (
            "rust-test",
            &[
                "Extract Rust test archive",
                "cargo nextest run",
                "Native writer lifecycle (Python 3.14)",
            ][..],
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        executable(dir, "bwrap", r#"printf '%s\n' "$@""#);
        // Only the namespace may run cargo; the fake one above starts nothing.
        executable(dir, "cargo", "exit 9");
        let sysroot = dir.join("toolchains/pinned");
        fs::create_dir_all(sysroot.join("bin")).unwrap();
        executable(dir, "rustc", &format!("echo {}", sysroot.display()));
        fs::create_dir(dir.join(".config")).unwrap();
        fs::write(dir.join(".config/nextest.toml"), "").unwrap();
        let env_file = dir.join("env");
        let path = format!("{}:/usr/bin:/bin", dir.display());
        let base = [
            ("PATH", path.as_str()),
            ("CI_SELF_HOSTED_RUN", "1"),
            ("RUNNER_TEMP", dir.to_str().unwrap()),
            ("RUST_SHARD_DIR", dir.to_str().unwrap()),
            ("RUST_PACKAGES", ""),
            ("GITHUB_ENV", env_file.to_str().unwrap()),
            ("GITHUB_WORKSPACE", dir.to_str().unwrap()),
        ];
        replay(&script(job, NAMESPACE), dir, &base);
        let exported = assignments(&env_file);
        let mut env = base.to_vec();
        env.extend(exported.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        let mount = format!(
            "--ro-bind\n{}\n/.plangraph-ci/toolchain\n--setenv\nPATH\n/.plangraph-ci/toolchain/bin:{path}\n",
            sysroot.display()
        );
        for name in users {
            let script = script(job, name).replace("${{ matrix.shard }}", "1");
            let args = replay(&script, dir, &env);
            assert!(args.contains(&mount), "{job} {name}: {args}");
            assert!(args.contains("\ncargo\nnextest\n"), "{job} {name}: {args}");
        }
    }
}

/// The canary is where a runner earns its label, so it refuses one that could not run a pool job.
#[test]
fn queue_canary_refuses_a_runner_without_the_archive_prerequisites() {
    let support = load(".github/workflows/ci-queue-support.yml");
    let script = steps(&support["jobs"]["runner-canary"])[0]["run"]
        .as_str()
        .unwrap()
        .to_owned();
    let admits = |os: &str, uid: u32, bwrap: Option<i32>, glibc: &str, pythons: &[&str]| {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        executable(dir, "id", &format!("echo {uid}"));
        executable(dir, "getconf", &format!("echo '{glibc}'"));
        if let Some(status) = bwrap {
            executable(dir, "bwrap", &format!("exit {status}"));
        }
        for python in pythons {
            let installed = dir.join("Python").join(python);
            fs::create_dir_all(&installed).unwrap();
            fs::write(installed.join("x64.complete"), "").unwrap();
        }
        Command::new("/bin/bash")
            .args(["-e", "-c", &script])
            .env_clear()
            .env("PATH", dir)
            .env("RUNNER_OS", os)
            .env("RUNNER_TOOL_CACHE", dir)
            .status()
            .unwrap()
            .success()
    };
    let both = &["3.12.9", "3.14.2"][..];
    assert!(admits("Linux", 1000, Some(0), "glibc 2.39", both));
    assert!(!admits("macOS", 1000, Some(0), "glibc 2.39", both));
    assert!(!admits("Linux", 0, Some(0), "glibc 2.39", both));
    assert!(!admits("Linux", 1000, None, "glibc 2.39", both));
    assert!(!admits("Linux", 1000, Some(1), "glibc 2.39", both));
    assert!(!admits("Linux", 1000, Some(0), "glibc 2.35", both));
    for one in both {
        assert!(!admits("Linux", 1000, Some(0), "glibc 2.39", &[one]));
    }
}
