//! Replays of the steps that hand out the pool and keep a pool run to itself.
use crate::{load, step_named, steps, workflow};
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::Command;

const RESOLVE: &str = "Resolve the merge-queue runner jobs";
const ISOLATION: &str = "Pool run isolation";
const NAMESPACE: &str = "Set up Rust archive namespace";

fn executable(dir: &Path, name: &str, text: &str) {
    write_ready_script(dir, name, &format!("#!/bin/sh\n{text}\n"));
}

/// Run one step script the way Actions does, with only the given environment.
fn replay(script: &str, cwd: &Path, env: &[(&str, &str)]) {
    let out = Command::new("bash")
        .args(["-e", "-c", script])
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().copied())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

fn script(job: &str, name: &str) -> String {
    let wf = workflow();
    let step = step_named(&wf["jobs"][job], name).unwrap_or_else(|| panic!("{job}: {name}"));
    step["run"].as_str().unwrap().to_owned()
}

fn position(job: &Value, found: impl Fn(&Value) -> bool) -> usize {
    steps(job).iter().position(|step| found(step)).unwrap()
}

/// The hand-out follows the suite selection and reads what the workflow really selected.
#[test]
fn queue_hand_out_follows_the_suite_selection() {
    let wf = workflow();
    let select = &wf["jobs"]["select"];
    let at = |id: &str| position(select, |step| step["id"] == id);
    assert!(at("base-policy") < at("sel") && at("sel") < at("spike-runner"));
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
            "CI_QUEUE_RUST": "${{ steps.sel.outputs.rust }}",
            "CI_QUEUE_AFFECTED": "${{ steps.sel.outputs.affected }}",
            "CI_QUEUE_RUST_SPIKE": "${{ steps.sel.outputs.rust-spike }}",
            "POLICY_ARCHIVE": "${{ steps.base-policy.outputs.path }}",
            "POLICY_SHA256": "${{ steps.base-policy.outputs.sha256 }}",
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

/// The base program answers with `program`; returns the two outputs the step wrote.
fn hand_out(program: &str, damage: bool) -> String {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    executable(dir, "plangraph", program);
    let archive = dir.join("plangraph.tar");
    let tar = Command::new("tar")
        .arg("-cf")
        .arg(&archive)
        .arg("-C")
        .arg(dir)
        .arg("plangraph")
        .status()
        .unwrap();
    assert!(tar.success());
    let sum = Command::new("sha256sum").arg(&archive).output().unwrap();
    let mut sha = String::from_utf8(sum.stdout).unwrap()[..64].to_owned();
    if damage {
        sha = "0".repeat(64);
    }
    // Head code ran before this step and may have replaced the program it was handed.
    executable(dir, "replaced", "echo plangraph-queue-evil rust");
    let output = dir.join("output");
    let event = dir.join("event.json");
    let replaced = dir.join("replaced");
    replay(
        &script("select", RESOLVE),
        dir,
        &[
            ("PATH", "/usr/bin:/bin"),
            ("RUNNER_TEMP", dir.to_str().unwrap()),
            ("GITHUB_OUTPUT", output.to_str().unwrap()),
            ("GITHUB_EVENT_PATH", event.to_str().unwrap()),
            ("CI_BASE_POLICY", replaced.to_str().unwrap()),
            ("POLICY_ARCHIVE", archive.to_str().unwrap()),
            ("POLICY_SHA256", &sha),
        ],
    );
    fs::read_to_string(output).unwrap()
}

const HOSTED: &str = "label=ubuntu-24.04\njobs=\n";

#[test]
fn queue_hand_out_step_writes_the_validated_answer() {
    let answer = r#"[ "$1 $2" = "runner select-jobs" ] || exit 9
echo 'plangraph-queue-linux rust rust-test-1'"#;
    assert_eq!(
        hand_out(answer, false),
        "label=plangraph-queue-linux\njobs=rust rust-test-1\n"
    );
    assert_eq!(hand_out(answer, true), HOSTED);
    for bad in [
        "echo ubuntu-24.04",
        "echo plangraph-queue-linux",
        "echo 'plangraph-queue-linux rust-test-4'",
        "echo 'plangraph-queue-linux rust '",
        "echo 'self-hosted rust'",
        r#"echo '["plangraph-queue-linux"] rust'"#,
        "printf 'plangraph-queue-linux rust\\nlabel=self-hosted\\n'",
        "echo 'plangraph-queue-linux rust'; exit 1",
        "exit 0",
        r#"[ "$2" = select-pool ] && echo plangraph-queue-linux"#,
    ] {
        assert_eq!(hand_out(bad, false), HOSTED, "{bad}");
    }
}

/// In the merge run that brings in the new subcommand, the base program knows only `select-pool`.
#[test]
fn queue_old_base_program_keeps_only_the_spike_on_the_pool() {
    let old = |label: &str| {
        format!(r#"case "$2" in select-pool) echo {label} ;; *) echo "usage" >&2; exit 2 ;; esac"#)
    };
    assert_eq!(
        hand_out(&old("plangraph-queue-linux"), false),
        "label=plangraph-queue-linux\njobs=rust-spike\n"
    );
    assert_eq!(hand_out(&old("ubuntu-24.04"), false), HOSTED);
    assert_eq!(hand_out("exit 2", false), HOSTED);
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
                let condition = step["if"].as_str().unwrap_or_default();
                assert!(
                    condition.contains("env.CI_SELF_HOSTED_RUN != '1'"),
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
        fs::read_to_string(env)
            .unwrap()
            .lines()
            .map(|line| line.split_once('=').unwrap())
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect::<std::collections::BTreeMap<_, _>>()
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
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    executable(dir, "bwrap", r#"printf '%s\n' "$@""#);
    let sysroot = dir.join("toolchains/pinned");
    fs::create_dir_all(sysroot.join("bin")).unwrap();
    executable(dir, "rustc", &format!("echo {}", sysroot.display()));
    let env_file = dir.join("env");
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let base = [
        ("PATH", path.as_str()),
        ("CI_SELF_HOSTED_RUN", "1"),
        ("RUNNER_TEMP", dir.to_str().unwrap()),
        ("GITHUB_ENV", env_file.to_str().unwrap()),
        ("GITHUB_WORKSPACE", dir.to_str().unwrap()),
    ];
    replay(&script("rust", NAMESPACE), dir, &base);
    let written = fs::read_to_string(&env_file).unwrap();
    let wrapper = written
        .lines()
        .find_map(|line| line.strip_prefix("RUST_ARCHIVE_NAMESPACE="))
        .unwrap();
    let mut env = base.to_vec();
    env.push(("RUST_ARCHIVE_ROOT", "/.plangraph-ci"));
    let out = Command::new(wrapper)
        .args(["cargo", "nextest"])
        .env_clear()
        .envs(env)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let args = String::from_utf8(out.stdout).unwrap();
    let mount = format!(
        "--ro-bind\n{}\n/.plangraph-ci/toolchain\n--setenv\nPATH\n/.plangraph-ci/toolchain/bin:{path}\n",
        sysroot.display()
    );
    assert!(args.contains(&mount), "{args}");
}
