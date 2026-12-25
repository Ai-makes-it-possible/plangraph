//! Rules over .github/workflows/tests.yml and the CI actions. They are the rules that used to be pinned by Python
//! tests (job names, the Rust job steps, the toolchain pin, the runner expressions, the Windows commands), written
//! against the real files.
use regex::Regex;
use saphyr::{LoadableYamlNode, Scalar, Yaml};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
#[path = "ci_workflow_rules/apt_retries.rs"]
mod apt_retries;
#[cfg(target_os = "linux")]
#[path = "ci_workflow_rules/base_policy.rs"]
mod base_policy;
#[cfg(target_os = "linux")]
#[path = "ci_workflow_rules/bindings.rs"]
mod bindings;
#[path = "ci_workflow_rules/browser_deps.rs"]
mod browser_deps;
#[cfg(target_os = "linux")]
#[path = "ci_workflow_rules/by_base.rs"]
mod by_base;
#[cfg(target_os = "linux")]
#[path = "ci_workflow_rules/docs_only.rs"]
mod docs_only;
#[cfg(target_os = "linux")]
#[path = "ci_workflow_rules/page_selection.rs"]
mod page_selection;
#[path = "ci_workflow_rules/pull_request.rs"]
mod pull_request;
#[path = "ci_workflow_rules/pytest_selection.rs"]
mod pytest_selection;
#[path = "ci_workflow_rules/python_inputs.rs"]
mod python_inputs;
#[cfg(target_os = "linux")]
#[path = "ci_workflow_rules/queue_reuse.rs"]
mod queue_reuse;
#[path = "ci_workflow_rules/runner_routing.rs"]
mod runner_routing;
#[cfg(unix)]
#[path = "ci_workflow_rules/shared_helper.rs"]
mod shared_helper;
#[cfg(unix)]
#[path = "ci_workflow_rules/spec_only.rs"]
mod spec_only;
#[path = "ci_workflow_rules/toolchain.rs"]
mod toolchain;
#[cfg(target_os = "linux")]
#[path = "ci_workflow_rules/tree_reuse.rs"]
mod tree_reuse;
#[path = "ci_workflow_rules/ui_checks.rs"]
mod ui_checks;
const SETUP: &str = "./.github/actions/setup-rust";
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn json_of(node: &Yaml) -> Value {
    match node {
        Yaml::Value(Scalar::String(s)) => json!(s.to_string()),
        Yaml::Value(Scalar::Integer(i)) => json!(i),
        Yaml::Value(Scalar::FloatingPoint(f)) => json!(f64::from(*f)),
        Yaml::Value(Scalar::Boolean(b)) => json!(b),
        Yaml::Sequence(items) => Value::Array(items.iter().map(json_of).collect()),
        Yaml::Mapping(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                let key = match k {
                    Yaml::Value(Scalar::String(s)) => s.to_string(),
                    other => format!("{other:?}"),
                };
                out.insert(key, json_of(v));
            }
            Value::Object(out)
        }
        _ => Value::Null,
    }
}

fn load(path: &str) -> Value {
    let text = std::fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    let docs = Yaml::load_from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"));
    json_of(&docs[0])
}

fn workflow() -> Value {
    load(".github/workflows/tests.yml")
}

fn jobs(workflow: &Value) -> &Map<String, Value> {
    workflow["jobs"].as_object().expect("jobs")
}

fn steps(job: &Value) -> Vec<&Value> {
    job["steps"]
        .as_array()
        .map(|s| s.iter().collect())
        .unwrap_or_default()
}

fn needs(workflow: &Value, job: &str) -> Vec<String> {
    workflow["jobs"][job]["needs"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The `"key": "value"` pairs of a dict literal of tools/merge_batch_land.py.
fn python_table(name: &str) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(root().join("tools/merge_batch_land.py")).unwrap();
    let start = text
        .find(&format!("{name} = {{"))
        .unwrap_or_else(|| panic!("{name}"));
    let block = &text[start..start + text[start..].find("\n}").unwrap()];
    Regex::new(r#""([a-z-]+)":\s*"([^"]+)""#)
        .unwrap()
        .captures_iter(block)
        .map(|c| (c[1].to_owned(), c[2].to_owned()))
        .collect()
}

#[test]
fn every_job_has_a_distinct_name_and_every_pinned_name_exists() {
    let wf = workflow();
    let all = jobs(&wf);
    let expression = Regex::new(r"\$\{\{.*?\}\}").unwrap();
    let partition =
        Regex::new(r"\$\{\{ matrix\.partition == 1 && '([^']+)' \|\| '([^']+)' \}\}").unwrap();
    let mut names = HashSet::new();
    let mut pinned: HashMap<_, _> = python_table("JOB_DISPLAY").into_iter().collect();
    for (id, job) in all {
        let name = job["name"].as_str().unwrap_or("");
        assert!(!name.trim().is_empty(), "{id} has no display name");
        let display = if id == "rust-worker" {
            assert!(partition.is_match(name), "{id}: {name}");
            let second = partition.replace(name, "$2");
            assert!(names.insert(second.into_owned()), "{id}: {name}");
            partition.replace(name, "$1")
        } else {
            name.into()
        };
        if let Some(pin) = pinned.remove(id).filter(|_| id != "ci-gate") {
            assert_eq!(display, pin, "{id}");
        }
        assert!(
            names.insert(expression.replace_all(display.trim(), "N").into_owned()),
            "duplicate name: {display}"
        );
    }
    assert!(pinned.is_empty(), "pinned jobs missing: {pinned:?}");
    assert_eq!(wf["jobs"]["ci-gate"]["if"], json!("${{ always() }}"));
    for (id, prefix) in python_table("SHARD_DISPLAY") {
        let name = all
            .get(&id)
            .unwrap_or_else(|| panic!("SHARD_DISPLAY names {id}"))["name"]
            .as_str()
            .unwrap();
        assert!(
            name.starts_with(&format!("{prefix} (shard ")),
            "{id}: {name}"
        );
    }
}

#[test]
fn every_job_is_in_the_needs_of_ci_gate_except_the_optional_one() {
    let wf = workflow();
    let gate = needs(&wf, "ci-gate");
    for id in jobs(&wf).keys() {
        // The README container job needs Docker Hub and PyPI: no landing requirement (OPTIONAL_JOBS).
        // The policy publisher only saves later runs a build, so the gate never waits for it (D-7478).
        if id == "base-policy" {
            assert!(!gate.contains(id), "ci-gate must not wait for {id}");
        } else if id != "ci-gate" && id != "readme-clean" {
            assert!(gate.contains(id), "{id} is not in the needs of ci-gate");
        }
    }
    for id in &gate {
        assert!(
            wf["jobs"].get(id).is_some(),
            "ci-gate needs {id}, which is no job"
        );
    }
}

/// Keep the policy job conditions and comparison bases aligned with the gate.
#[test]
fn ci_gate_needs_every_always_job_and_passes_the_ratchet_bases() {
    let wf = workflow();
    let gate = needs(&wf, "ci-gate");
    for name in ["scrub", "file-size", "new-code-lang"] {
        assert!(gate.iter().any(|id| id == name), "{name}");
        let job = &jobs(&wf)[name];
        assert_eq!(job["needs"], "select");
        assert_eq!(
            job["if"],
            "${{ !cancelled() && needs.select.outputs.schedule-idle != 'true' && needs.select.outputs.duplicate == '' && needs.select.result != 'skipped' }}"
        );
    }
    assert!(gate.iter().any(|id| id == "changelog-docs"));
    assert!(!jobs(&wf).contains_key("early-policy"));
    let policy = &jobs(&wf)["new-code-lang"];
    for step in [
        "Commit trailers (base-pinned checker)",
        "Require MIGRATION on a keeper schema rise",
    ] {
        assert!(step_named(policy, step).is_some(), "{step}");
    }
    for (job, var, base) in [
        ("file-size", "FILESIZE_REQUIRE_BASE", "github.event.before || github.event_name == 'pull_request' && 'origin/main' || 'HEAD~1'"),
        ("changelog-docs", "CHANGELOG_BASE", "github.event.before || github.event.merge_group.base_sha || ''"),
    ] {
        let steps = steps(&jobs(&wf)[job]);
        assert_eq!(steps[0]["with"]["fetch-depth"], 0);
        let env = steps.iter().find_map(|step| step["env"][var].as_str()).unwrap();
        let queue_base = if job == "file-size" { "github.event.merge_group.base_sha || " } else { "" };
        assert_eq!(env, format!("${{{{ {queue_base}github.event_name == 'workflow_dispatch' && github.ref_name == 'main' && needs.select.outputs.base || github.event_name == 'push' && github.event.before != '{}' && {base} }}}}", "0".repeat(40)));
    }
}

/// The early classification bypasses the selector builds and README container.
#[test]
fn docs_only_skips_build_steps_and_readme_container() {
    let wf = workflow();
    let jobs = jobs(&wf);
    let select = &jobs["select"];
    assert_eq!(
        select["outputs"]["docs-only-head"],
        "${{ steps.docs-only.outputs.head }}"
    );
    for step in [
        step_named(select, "Build the base CI policy").unwrap(),
        step_named(select, "Select test suites").unwrap(),
        steps(select)
            .into_iter()
            .find(|step| step["uses"] == SETUP)
            .unwrap(),
    ] {
        assert_eq!(step["if"], "steps.docs-only.outputs.head == ''");
    }
    assert_eq!(jobs["readme-clean"]["needs"], "select");
    assert!(jobs["readme-clean"]["if"]
        .as_str()
        .unwrap()
        .contains("needs.select.outputs.docs-only-head == ''"));
    let spec_guard = step_named(&jobs["changelog-docs"], "Check spec skill links").unwrap();
    assert!(spec_guard["run"]
        .as_str()
        .unwrap()
        .contains("McpSetupSplitTests.test_no_dead_skill_paths_in_tracked_files"));
}

fn packages_of(script: &str, listed: &str) -> String {
    let first = script.lines().next().unwrap();
    let out = Command::new("bash")
        .args([
            "-c",
            &format!("{first}\nprintf \"%s|\" \"${{packages[@]}}\""),
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("RUST_PACKAGES", listed)
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

fn step_named<'a>(job: &'a Value, name: &str) -> Option<&'a Value> {
    steps(job).into_iter().find(|s| s["name"] == json!(name))
}

#[test]
fn rust_jobs_test_the_selected_crates_and_the_whole_workspace_without_a_list() {
    let wf = workflow();
    assert_eq!(
        wf["jobs"]["select"]["outputs"]["rust-packages"],
        json!("${{ steps.sel.outputs.rust-packages }}")
    );
    let gate = needs(&wf, "ci-gate");
    // The archive step of the job rust, and the clippy step of some job that ci-gate needs.
    let archive =
        step_named(&wf["jobs"]["rust"], "cargo nextest archive").expect("archive step in rust");
    let clippy = gate
        .iter()
        .filter_map(|id| step_named(&wf["jobs"][id.as_str()], "cargo clippy"))
        .find(|s| {
            s["run"]
                .as_str()
                .unwrap_or("")
                .contains("--all-targets -- -D warnings")
        })
        .expect("a job in ci-gate's needs runs cargo clippy -D warnings");
    for (step, cargo) in [
        (clippy, "cargo clippy \"${packages[@]}\" --all-targets"),
        (
            archive,
            "cargo nextest archive --profile ci \"${packages[@]}\"",
        ),
    ] {
        assert_eq!(
            step["env"]["RUST_PACKAGES"],
            json!("${{ needs.select.outputs.rust-packages }}")
        );
        let run = step["run"].as_str().unwrap();
        assert!(run.contains(cargo), "{cargo}");
        assert_eq!(packages_of(run, ""), "|");
        assert_eq!(packages_of(run, "a b"), "-p|a|-p|b|");
    }
    // Both Windows legs: each crate runs when the selection names it or names no crates.
    for (job, crate_name) in [
        ("rust-windows", "pg-spawnd"),
        ("rust-windows-core", "pg-worker-core"),
    ] {
        let step = step_named(&wf["jobs"][job], &format!("cargo test -p {crate_name}"))
            .unwrap_or_else(|| panic!("{job} lacks the step for {crate_name}"));
        let cond = step["if"].as_str().unwrap();
        assert!(
            cond.contains("needs.select.outputs.rust-packages == '' ||"),
            "{cond}"
        );
        assert!(cond.contains(&format!("' {crate_name} '")), "{cond}");
        assert!(
            cond.starts_with("needs.") || cond.starts_with("${{ !cancelled() && ("),
            "{cond}"
        );
        assert!(step["run"].as_str().unwrap().contains("--no-fail-fast"));
    }
}

#[test]
fn the_windows_legs_together_run_the_two_crates_of_the_windows_selection() {
    let workflow = std::fs::File::open(root().join(".github/workflows/tests.yml")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .arg("windows-ci-commands")
        .stdin(workflow)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let commands: Vec<Vec<String>> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        commands
            .iter()
            .map(|argv| argv.join(" "))
            .collect::<Vec<_>>(),
        [
            "cargo test -p pg-spawnd --no-fail-fast",
            "cargo test --locked -p plangraph-cli --test setup_contract --no-fail-fast",
            "cargo test -p pg-worker-core --no-fail-fast"
        ]
    );
}

const FORK_GUARD: &str = "(github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == github.repository)";

/// Check GitHub-owned placement expressions and the repository-wide label guard.
#[test]
fn only_the_expected_jobs_may_run_on_a_workstation_runner() {
    runner_routing::assert_workflow_runner_labels();
    let linux =
        format!("vars.CI_SELF_HOSTED == '1' && vars.CI_LINUX_RUNNER_LABELS != '' && {FORK_GUARD}");
    let win = format!(
        "vars.CI_SELF_HOSTED_WIN == '1' && vars.CI_WIN_RUNNER_LABELS != '' && {FORK_GUARD}"
    );
    let mut expected = [
        "helper",
        "postgres-fixtures-build",
        "pytest",
        "rust",
        "rust-lint",
        "rust-cross",
        "rust-test",
        "rust-worker",
        "rust-spike",
        "rust-windows",
        "rust-windows-core",
    ];
    let wf = workflow();
    let mut seen = vec![];
    for (id, job) in jobs(&wf) {
        let runner = job["runs-on"].as_str().unwrap();
        if expected.contains(&id.as_str()) {
            seen.push(id.as_str());
            if let Some((want, _)) = runner_routing::queue_jobs::expected(id) {
                assert_eq!(runner, want, "{id}");
                continue;
            }
            let (cond, labels, fallback) = if id.starts_with("rust-windows") {
                (&win, "CI_WIN_RUNNER_LABELS", "windows-latest")
            } else {
                (&linux, "CI_LINUX_RUNNER_LABELS", "ubuntu-24.04")
            };
            assert_eq!(
                runner,
                format!("${{{{ {cond} && fromJSON(vars.{labels}) || '{fallback}' }}}}"),
                "{id}"
            );
        } else {
            assert_eq!(runner, "ubuntu-24.04", "{id}");
        }
    }
    seen.sort();
    expected.sort();
    assert_eq!(seen, expected);
}
