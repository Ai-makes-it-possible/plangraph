//! Drive the real ci-gate steps: each former job by the outcome of its step, programs built from the base.
use super::expressions::render;
use super::one_build::{bash, script};
use super::{root, step_named, workflow, Value};
use pg_worker_core::ci_docs_only::SUITES;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The needs object of a green full merge group with the pool off, as the workflow's jobs report it.
pub(super) fn green_needs() -> Value {
    let mut outputs = json!({"full": "true", "tree-guard-mode": "required", "base": "base"});
    for suite in SUITES {
        outputs[suite] = json!("true");
    }
    let mut needs = json!({"select": {"result": "success", "outputs": outputs}});
    for job in ["new-code-lang", "rust-cross", "rust-test"]
        .into_iter()
        .chain(SUITES)
    {
        needs[job] = json!({"result": "success", "outputs": {}});
    }
    for name in [
        "scrub",
        "file-size",
        "new-code",
        "trailers",
        "migration",
        "spec-links",
        "changelog",
    ] {
        needs["new-code-lang"]["outputs"][name] = json!("success");
    }
    for name in ["fmt", "clippy"] {
        needs["new-code-lang"]["outputs"][name] = json!("success");
        needs["rust-cross"]["outputs"][name] = json!("skipped");
    }
    needs
}

/// The green needs object with one step outcome replaced.
fn with(job: &str, output: &str, value: &str) -> Value {
    let mut needs = green_needs();
    needs[job]["outputs"][output] = json!(value);
    needs
}

/// The step's variables as the workflow binds them: each `needs.` expression read from the needs object,
/// every other variable empty.
fn bound(step: &Value, needs: &Value) -> BTreeMap<String, String> {
    let lookup = |name: &str| {
        let path = name.strip_prefix("needs.").unwrap_or_default();
        path.split('.')
            .fold(needs, |value, key| &value[key])
            .clone()
    };
    step["env"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| {
            let text = value.as_str().unwrap_or_default();
            let filled = if text.contains("needs.") && !text.contains("toJSON") {
                render(text, &lookup)
            } else {
                String::new()
            };
            (key.clone(), filled)
        })
        .collect()
}

/// Run a ci-gate step with its bound variables and the given event values.
fn run(name: &str, needs: &Value, event: &[(&str, &str)]) -> (bool, String) {
    let wf = workflow();
    let step = step_named(&wf["jobs"]["ci-gate"], name).unwrap();
    let mut envs = bound(step, needs);
    let json = serde_json::to_string_pretty(needs).unwrap();
    envs.insert("NEEDS_JSON".into(), json);
    for (key, value) in event {
        envs.insert((*key).into(), (*value).into());
    }
    let envs: Vec<_> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let (passed, stdout, stderr) = bash(script(step), &root(), &envs);
    (passed, stdout + &stderr)
}

/// Run the real `Gate` step of a merge group with the real CLI as the policy.
pub(super) fn gate(needs: &Value) -> (bool, String) {
    let event = [
        ("EVENT", "merge_group"),
        ("BASE_SHA", "base"),
        ("HEAD_SHA", "head"),
        ("PR_BASE_REF", "main"),
        ("PR_HEAD_REF", "queue/fixture"),
        ("PR_LABELS", "[]"),
        ("CI_BASE_POLICY", env!("CARGO_BIN_EXE_plangraph")),
    ];
    run("Gate", needs, &event)
}

#[test]
fn the_gate_passes_only_when_every_check_step_succeeded() {
    let (passed, log) = gate(&green_needs());
    assert!(passed && log.contains("ci-gate: ok"), "{log}");
    for (output, value, refusal) in [
        ("scrub", "failure", "scrub: failure"),
        ("scrub", "", "scrub: skipped"),
        ("file-size", "skipped", "file-size: skipped"),
        ("file-size", "cancelled", "file-size: cancelled"),
        ("new-code", "failure", "new-code-lang: failure"),
        ("changelog", "failure", "changelog-docs: failure"),
        ("spec-links", "failure", "changelog-docs: failure"),
        ("fmt", "failure", "Rust lint did not pass, cargo fmt"),
        ("clippy", "skipped", "Rust lint did not pass, cargo clippy"),
        ("clippy", "", "Rust lint did not pass, cargo clippy"),
    ] {
        let (passed, log) = gate(&with("new-code-lang", output, value));
        assert!(!passed && log.contains(refusal), "{output}={value}: {log}");
    }
    let (passed, log) = gate(&with("new-code-lang", "spec-links", "skipped"));
    assert!(passed, "{log}");
    // With the pool on, the same two steps run in rust-cross.
    let mut pool = green_needs();
    for name in ["fmt", "clippy"] {
        pool["new-code-lang"]["outputs"][name] = json!("skipped");
        pool["rust-cross"]["outputs"][name] = json!("success");
    }
    let (passed, log) = gate(&pool);
    assert!(passed, "{log}");
    for (name, step) in [("fmt", "cargo fmt"), ("clippy", "cargo clippy")] {
        let mut red = pool.clone();
        red["rust-cross"]["outputs"][name] = json!("failure");
        let (passed, log) = gate(&red);
        assert!(!passed && log.contains(step), "{name}: {log}");
    }
    let mut no_rust = with("new-code-lang", "clippy", "");
    no_rust["select"]["outputs"]["rust"] = json!("false");
    let (passed, log) = gate(&no_rust);
    assert!(passed, "no Rust selected: {log}");
}

/// A failed migration step turns the job red; the language check keeps its own outcome.
#[test]
fn a_failed_early_step_leaves_the_language_check_to_its_own_step() {
    let mut needs = with("new-code-lang", "migration", "failure");
    needs["new-code-lang"]["result"] = json!("failure");
    let (passed, log) = gate(&needs);
    assert!(passed, "the migration fallback judges this: {log}");
}

#[test]
fn the_gate_refuses_a_missing_job() {
    for (job, refusal) in [
        ("new-code-lang", "new-code-lang: skipped"),
        ("rust-test", "rust-test: missing"),
    ] {
        let mut needs = green_needs();
        // The pool's lint outcomes, so the job under test is what the gate misses.
        for name in ["fmt", "clippy"] {
            needs["rust-cross"]["outputs"][name] = json!("success");
        }
        needs.as_object_mut().unwrap().remove(job);
        let (passed, log) = gate(&needs);
        assert!(!passed && log.contains(refusal), "{job}: {log}");
    }
}

#[test]
fn a_failed_check_step_refuses_while_the_later_lint_still_counts_for_itself() {
    let mut needs = with("new-code-lang", "scrub", "failure");
    needs["new-code-lang"]["result"] = json!("failure");
    let (passed, log) = gate(&needs);
    assert!(!passed, "{log}");
    assert!(log.contains("scrub: failure"), "{log}");
    assert!(
        !log.contains("file-size:") && !log.contains("Rust lint"),
        "{log}"
    );
}

/// A former job name in the needs object cannot speak for the step.
#[test]
fn a_step_outcome_decides_over_an_earlier_key_of_the_same_name() {
    let mut needs = with("new-code-lang", "scrub", "failure");
    needs["scrub"] = json!({"result": "success"});
    let (passed, log) = gate(&needs);
    assert!(!passed && log.contains("scrub: failure"), "{log}");
}

#[test]
fn a_reusing_pull_request_still_needs_its_changelog_outcome() {
    for (changelog, spec_links, passes) in [
        ("success", "success", true),
        ("success", "skipped", true),
        ("skipped", "success", false),
        ("success", "failure", false),
        ("", "", false),
    ] {
        let mut needs = with("new-code-lang", "changelog", changelog);
        needs["new-code-lang"]["outputs"]["spec-links"] = json!(spec_links);
        needs["select"]["outputs"]["duplicate"] = json!("success");
        let step = "Gate (jobs added beside the suites)";
        let (passed, log) = run(step, &needs, &[("EVENT", "pull_request")]);
        assert_eq!(passed, passes, "{changelog} {spec_links}: {log}");
    }
}

/// Stubs that record what a step starts: `cargo` logs the marker of the tree it builds in.
fn stubs(dir: &Path) -> (String, PathBuf) {
    let bin = dir.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = dir.join("cargo.log");
    let cargo = format!(
        "#!/bin/sh\ntree=rust\nargs=\"$*\"\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = --manifest-path ]; then tree=$(dirname \"$2\"); fi\n  shift\ndone\nprintf '%s|%s\\n' \"$(cat \"$tree/marker\" 2>/dev/null)\" \"$args\" >> '{}'\n",
        log.display()
    );
    pg_worker_core::executable_test_support::write_ready_script(&bin, "cargo", &cargo);
    (format!("{}:/usr/bin:/bin", bin.display()), log)
}

/// The one head build the gate step keeps: a dispatch or a new ref has no base commit to build from.
#[test]
fn the_only_head_build_of_the_gate_step_is_the_fallback_without_a_base() {
    let wf = workflow();
    let step = step_named(&wf["jobs"]["ci-gate"], "Gate").unwrap();
    let text = script(step);
    let lines: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .collect();
    let builds: Vec<_> = (0..lines.len())
        .filter(|&at| lines[at].starts_with("cargo "))
        .collect();
    assert_eq!(builds.len(), 1);
    let guard = lines[builds[0] - 1];
    assert!(
        guard.contains("workflow_dispatch") && guard.contains("^0+$"),
        "{guard}"
    );
    let dir = tempfile::tempdir().unwrap();
    let (path, log) = stubs(dir.path());
    for tool in ["git", "python3"] {
        pg_worker_core::executable_test_support::write_ready_script(
            &dir.path().join("bin"),
            tool,
            "#!/bin/sh\nexit 0\n",
        );
    }
    let zeros = "0".repeat(40);
    for (event, base, policy, builds) in [
        ("pull_request", "base", "", false),
        ("merge_group", "base", "", false),
        ("push", "base", "", false),
        ("pull_request", "base", "true", false),
        ("merge_group", "base", "true", false),
        ("workflow_dispatch", "", "", true),
        ("push", zeros.as_str(), "", true),
    ] {
        let _ = std::fs::remove_file(&log);
        let mut envs: Vec<(&str, &str)> = step["env"]
            .as_object()
            .unwrap()
            .keys()
            .map(|key| (key.as_str(), ""))
            .collect();
        let mode = if event == "merge_group" {
            "required"
        } else {
            "off"
        };
        envs.extend([
            ("PATH", path.as_str()),
            ("RUNNER_TEMP", dir.path().to_str().unwrap()),
            ("NEEDS_JSON", "{\"select\": {}}"),
            ("EVENT", event),
            ("BASE_SHA", base),
            ("SELECT_BASE", base),
            ("SELECT_FULL", "true"),
            ("SELECT_PYTEST", "true"),
            ("SELECT_TREE_GUARD_MODE", mode),
            ("CI_BASE_POLICY", policy),
        ]);
        let (passed, _, stderr) = bash(text, dir.path(), &envs);
        assert!(passed, "{event} {base} {policy}: {stderr}");
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(!ran.is_empty(), builds, "{event} {base} {policy}: {ran}");
        assert!(!builds || ran.contains("ci gate"), "{ran}");
    }
}

/// A repository whose base and head differ in the marker every build would read.
fn repository(dir: &Path) -> (PathBuf, String, String) {
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join("tools")).unwrap();
    std::fs::create_dir_all(repo.join("rust")).unwrap();
    let git = |args: &[&str]| {
        let out = pg_worker_core::git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main", "--template="]);
    pg_worker_core::executable_test_support::write_executable(
        repo.join("tools/ci_commit_gate.py"),
        std::fs::read(root().join("tools/ci_commit_gate.py")).unwrap(),
    );
    std::fs::write(repo.join("tools/ci_commit_exempt.txt"), "").unwrap();
    std::fs::write(repo.join("rust/marker"), "base").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "base\n\nWriter: mimo-v2.6-flash run-1"]);
    let base = git(&["rev-parse", "HEAD"]);
    git(&["switch", "-qc", "topic"]);
    std::fs::write(repo.join("rust/marker"), "head").unwrap();
    git(&["add", "."]);
    git(&[
        "commit",
        "-qm",
        "change\n\nWriter: mimo-v2.6-flash run-1\nChangelog: skip (fixture)",
    ]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&["switch", "-q", "main"]);
    git(&["merge", "-q", "--no-ff", "topic", "-m", "merge"]);
    (repo, base, head)
}

/// The base checker starts its coverage program from the checkout it stands in: that must be the base.
#[test]
fn the_trailer_fallback_builds_its_program_from_the_base_commit() {
    let wf = workflow();
    let step = step_named(&wf["jobs"]["ci-gate"], "Commit trailers").unwrap();
    assert_eq!(
        step["env"]["EARLY"],
        "${{ needs.new-code-lang.outputs.trailers }}"
    );
    let dir = tempfile::tempdir().unwrap();
    let (path, log) = stubs(dir.path());
    let (repo, base, head) = repository(dir.path());
    let event = dir.path().join("event.json");
    let pull = json!({"pull_request": {"head": {"sha": head}, "title": "change", "body": ""}});
    std::fs::write(&event, pull.to_string()).unwrap();
    for (early, checks) in [("success", false), ("skipped", true), ("", true)] {
        let _ = std::fs::remove_file(&log);
        let temp = tempfile::tempdir().unwrap();
        let (passed, stdout, stderr) = bash(
            script(step),
            &repo,
            &[
                ("PATH", path.as_str()),
                ("HOME", temp.path().to_str().unwrap()),
                ("TMPDIR", temp.path().to_str().unwrap()),
                ("RUNNER_TEMP", temp.path().to_str().unwrap()),
                ("GITHUB_EVENT_PATH", event.to_str().unwrap()),
                ("EVENT", "pull_request"),
                ("PR_BASE", &base),
                ("PR_HEAD", &head),
                ("PUSH_BEFORE", ""),
                ("PUSH_AFTER", ""),
                ("EARLY", early),
            ],
        );
        assert!(passed, "{early}: {stdout}{stderr}");
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(!ran.is_empty(), checks, "{early}: {ran}");
        for line in ran.lines() {
            assert!(
                line.starts_with("base|") && line.contains("--plan-item-trailers"),
                "{line}"
            );
        }
    }
}

#[test]
fn the_go_check_without_a_prebuilt_program_builds_the_base_tree() {
    let wf = workflow();
    let step = step_named(&wf["jobs"]["ci-gate"], "Verify computed GO").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (path, log) = stubs(dir.path());
    let (repo, _, _) = repository(dir.path());
    assert!(pg_worker_core::git_test_support::command(&repo)
        .args(["diff", "--quiet", "HEAD", "topic"])
        .status()
        .unwrap()
        .success());
    let evidence = dir.path().join("evidence.json");
    std::fs::write(&evidence, "{}").unwrap();
    for (policy, builds) in [("", true), ("true", false)] {
        let _ = std::fs::remove_file(&log);
        let (passed, _, stderr) = bash(
            script(step),
            &repo,
            &[
                ("PATH", path.as_str()),
                ("TMPDIR", dir.path().to_str().unwrap()),
                ("GO_EVIDENCE", evidence.to_str().unwrap()),
                ("CI_BASE_POLICY", policy),
            ],
        );
        assert!(passed, "{stderr}");
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(!ran.is_empty(), builds, "{ran}");
        assert!(
            !builds || ran.starts_with("base|run ") && ran.contains("land-train go-verify"),
            "{ran}"
        );
    }
}
