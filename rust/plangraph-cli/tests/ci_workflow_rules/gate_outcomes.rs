//! Drive the real ci-gate steps: each former job by the outcome of its step, programs built from the base.
use super::one_build::{bash, script};
use super::{root, step_named, workflow, Command, Value};
use serde_json::json;
use std::path::{Path, PathBuf};

const SUITES: [&str; 6] = [
    "pytest",
    "pytest-postgres",
    "rust",
    "rust-worker",
    "rust-spike",
    "browser",
];

/// The needs object of a green full merge group, as the workflow's jobs report it.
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
    needs
}

/// Run the real `Gate` step with the real CLI as the policy and every one of its variables set.
pub(super) fn gate(needs: &Value, changed: &[(&str, &str)]) -> (bool, String) {
    let wf = workflow();
    let step = step_named(&wf["jobs"]["ci-gate"], "Gate").unwrap();
    let needs = serde_json::to_string_pretty(needs).unwrap();
    let mut envs: std::collections::BTreeMap<&str, &str> = step["env"]
        .as_object()
        .unwrap()
        .keys()
        .map(|key| (key.as_str(), ""))
        .collect();
    for (key, value) in [
        ("NEEDS_JSON", needs.as_str()),
        ("EVENT", "merge_group"),
        ("BASE_SHA", "base"),
        ("HEAD_SHA", "head"),
        ("PR_BASE_REF", "main"),
        ("PR_HEAD_REF", "queue/fixture"),
        ("PR_LABELS", "[]"),
        ("SELECT_FULL", "true"),
        ("SELECT_TREE_GUARD_MODE", "required"),
        ("SELECT_PYTEST", "true"),
        ("SELECT_BASE", "base"),
        ("SELECT_RESULT", "success"),
        ("SELECT_RUST", "true"),
        ("SCRUB", "success"),
        ("FILE_SIZE", "success"),
        ("SPEC_LINKS", "success"),
        ("CHANGELOG", "success"),
        ("FMT", "success "),
        ("CLIPPY", "success "),
        ("CI_BASE_POLICY", env!("CARGO_BIN_EXE_plangraph")),
    ]
    .into_iter()
    .chain(changed.iter().copied())
    {
        envs.insert(key, value);
    }
    let envs: Vec<_> = envs.into_iter().collect();
    let (passed, stdout, stderr) = bash(script(step), &root(), &envs);
    (passed, stdout + &stderr)
}

#[test]
fn the_gate_passes_only_when_every_check_step_succeeded() {
    let needs = green_needs();
    let (passed, log) = gate(&needs, &[]);
    assert!(passed && log.contains("ci-gate: ok"), "{log}");
    for (variable, value, refusal) in [
        ("SCRUB", "failure", "scrub: failure"),
        ("SCRUB", "", "scrub: skipped"),
        ("FILE_SIZE", "skipped", "file-size: skipped"),
        ("FILE_SIZE", "cancelled", "file-size: cancelled"),
        ("CHANGELOG", "failure", "changelog-docs: failure"),
        ("SPEC_LINKS", "failure", "changelog-docs: failure"),
        (
            "FMT",
            "failure skipped",
            "Rust lint did not pass, cargo fmt",
        ),
        (
            "CLIPPY",
            "skipped failure",
            "Rust lint did not pass, cargo clippy",
        ),
        (
            "CLIPPY",
            "skipped skipped",
            "Rust lint did not pass, cargo clippy",
        ),
        ("CLIPPY", " ", "Rust lint did not pass, cargo clippy"),
    ] {
        let (passed, log) = gate(&needs, &[(variable, value)]);
        assert!(
            !passed && log.contains(refusal),
            "{variable}={value}: {log}"
        );
    }
    let (passed, log) = gate(
        &needs,
        &[("SPEC_LINKS", "skipped"), ("FMT", "skipped success")],
    );
    assert!(passed, "{log}");
    let (passed, log) = gate(&needs, &[("SELECT_RUST", "false"), ("CLIPPY", " ")]);
    assert!(passed, "no Rust selected: {log}");
}

#[test]
fn the_gate_refuses_a_missing_job() {
    for job in ["new-code-lang", "rust-test"] {
        let mut needs = green_needs();
        needs.as_object_mut().unwrap().remove(job);
        let (passed, log) = gate(&needs, &[]);
        assert!(!passed && log.contains(&format!("{job}: missing")), "{log}");
    }
}

#[test]
fn a_failed_check_step_refuses_while_the_later_lint_still_counts_for_itself() {
    let mut needs = green_needs();
    needs["new-code-lang"]["result"] = json!("failure");
    let (passed, log) = gate(&needs, &[("SCRUB", "failure")]);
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
    let mut needs = green_needs();
    needs["scrub"] = json!({"result": "success"});
    let (passed, log) = gate(&needs, &[("SCRUB", "failure")]);
    assert!(!passed && log.contains("scrub: failure"), "{log}");
}

#[test]
fn a_reusing_pull_request_still_needs_its_changelog_outcome() {
    let wf = workflow();
    let step = step_named(
        &wf["jobs"]["ci-gate"],
        "Gate (jobs added beside the suites)",
    )
    .unwrap();
    for (changelog, spec_links, passes) in [
        ("success", "success", true),
        ("success", "skipped", true),
        ("skipped", "skipped", false),
        ("success", "failure", false),
        ("", "", false),
    ] {
        let (passed, _, stderr) = bash(
            script(step),
            &root(),
            &[
                ("EVENT", "pull_request"),
                ("SELECT_RESULT", "success"),
                ("DUPLICATE", "success"),
                ("CHANGELOG", changelog),
                ("SPEC_LINKS", spec_links),
            ],
        );
        assert_eq!(passed, passes, "{changelog} {spec_links}: {stderr}");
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
    let fallback = "elif [ \"$EVENT\" = workflow_dispatch ] || [[ \"$BASE_SHA\" =~ ^0+$ ]]; then\n";
    let builds = text
        .lines()
        .filter(|line| line.trim_start().starts_with("cargo "))
        .count();
    assert_eq!(builds, 1);
    assert!(text
        .split_once(fallback)
        .is_some_and(|(_, tail)| tail.trim_start().starts_with("cargo run ")));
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
    std::fs::copy(
        root().join("tools/ci_commit_gate.py"),
        repo.join("tools/ci_commit_gate.py"),
    )
    .unwrap();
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
    assert!(Command::new("git")
        .current_dir(&repo)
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
