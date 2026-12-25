//! The selection step replayed: who selects, and that a changed selector never selects less.
use super::bindings::{commit, git};
use super::{step_named, workflow, Command};
use pg_worker_core::ci_docs_only::{ALWAYS, SUITES};
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

const SELECT: &str = "Select test suites";
const ROUTER: &str = "rust/plangraph-cli/src/ci_select/by_base.rs";
/// What a pull request's selector that selects nothing reports.
const NOTHING: &str = "pytest=false\npytest-postgres=false\nrust=false\nrust-worker=false\nrust-spike=false\nbrowser=false\nfull=false\naffected=true\ntree-guard-mode=text-only\n";

struct Ran {
    outputs: BTreeMap<String, String>,
    log: String,
    summary: String,
    candidate_ran: bool,
}

/// Run the workflow's own step on a pull request with `change` on a base that can or cannot route.
fn select(base_routes: bool, base_program: bool, change: &[(&str, &str)], report: &str) -> Ran {
    select_on("pull_request", base_routes, base_program, change, report)
}

fn select_on(
    event: &str,
    base_routes: bool,
    base_program: bool,
    change: &[(&str, &str)],
    report: &str,
) -> Ran {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    let router = if base_routes { ROUTER } else { "README.md" };
    let base = commit(
        &repo,
        &[
            (router, "base\n"),
            (
                "rust/Cargo.toml",
                "[workspace]\nmembers = [\"plangraph-cli\"]\n",
            ),
            (
                "rust/plangraph-cli/Cargo.toml",
                "[package]\nname = \"plangraph-cli\"\nversion = \"0.1.0\"\n",
            ),
        ],
    );
    let head = commit(&repo, change);
    write_ready_script(
        dir.path(),
        "cargo",
        "#!/bin/bash\nprintf '%s\\n' \"$*\" >> \"$CARGO_CALLS\"\ncat \"$CANDIDATE_REPORT\" >> \"$GITHUB_OUTPUT\"\n",
    );
    let file = |name: &str| -> PathBuf { dir.path().join(name) };
    fs::write(file("report"), report).unwrap();
    let script = step_named(&workflow()["jobs"]["select"], SELECT).unwrap()["run"]
        .as_str()
        .unwrap()
        .replace("${{ github.event_name }}", event);
    let mut command = Command::new("bash");
    command
        .args(["-e", "-o", "pipefail", "-c", &script])
        .current_dir(&repo)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
        .envs([
            ("BASE_SHA", base.as_str()),
            ("HEAD_SHA", &head),
            ("PR_ACTION", "synchronize"),
            ("PR_BASE_REF", "main"),
            ("PR_HEAD_REF", "codex/batch-fixture"),
            ("PR_LABELS", "[]"),
            ("REUSE_FULL", "false"),
        ])
        .env("RUNNER_TEMP", dir.path())
        .env("GITHUB_OUTPUT", file("output"))
        .env("GITHUB_STEP_SUMMARY", file("summary"))
        .env("CANDIDATE_REPORT", file("report"))
        .env("CARGO_CALLS", file("calls"));
    if base_program {
        command.env("CI_BASE_POLICY", env!("CARGO_BIN_EXE_plangraph"));
    }
    let out = command.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let calls = fs::read_to_string(file("calls")).unwrap_or_default();
    if !calls.is_empty() {
        // The fixture's base predates range selection, so its queue selection is always full.
        let full = if event == "merge_group" {
            "--full "
        } else {
            ""
        };
        assert!(
            calls.starts_with(&format!("run --quiet --locked --manifest-path rust/Cargo.toml -p plangraph-cli --bin plangraph -- ci select {full}--event {event} ")),
            "{calls}"
        );
        assert_eq!(calls.lines().count(), 1, "{calls}");
    }
    Ran {
        outputs: fs::read_to_string(file("output"))
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.into(), value.into()))
            .collect(),
        log: String::from_utf8(out.stderr).unwrap(),
        summary: fs::read_to_string(file("summary")).unwrap_or_default(),
        candidate_ran: !calls.is_empty(),
    }
}

const RUST_CHANGE: (&str, &str) = ("rust/plangraph-cli/src/doctor.rs", "fn doctor() {}\n");
const SELECTOR_CHANGE: (&str, &str) = ("rust/plangraph-cli/src/ci_select/selection.rs", "//\n");

fn assert_timed(ran: &Ran) {
    assert!(ran.log.contains("Select test suites ran "), "{}", ran.log);
}

#[test]
fn an_unchanged_selector_is_the_base_program_alone() {
    let ran = select(true, true, &[RUST_CHANGE], NOTHING);
    assert!(!ran.candidate_ran, "{}", ran.log);
    assert_eq!(ran.outputs["rust"], "true");
    assert_eq!(ran.outputs["rust-packages"], "plangraph-cli");
    assert!(ran.log.contains("the base program alone"), "{}", ran.log);
    // The list the base program decides by is printed.
    assert!(ran.log.contains(
        "selector sources: rust/plangraph-cli/Cargo.toml rust/plangraph-cli/src/ci_select/"
    ));
    assert_timed(&ran);
}

#[test]
fn a_new_test_target_of_the_pull_request_is_selected() {
    let ran = select(
        true,
        true,
        &[("rust/plangraph-cli/tests/new.rs", "#[test]\nfn new() {}\n")],
        NOTHING,
    );
    assert!(!ran.candidate_ran, "{}", ran.log);
    assert_eq!(ran.outputs["rust"], "true");
    assert_eq!(ran.outputs["rust-packages"], "plangraph-cli");
    // A new crate comes from the manifests of the pull request's tree.
    let ran = select(
        true,
        true,
        &[
            (
                "rust/Cargo.toml",
                "[workspace]\nmembers = [\"plangraph-cli\", \"new\"]\n",
            ),
            (
                "rust/new/Cargo.toml",
                "[package]\nname = \"new-crate\"\nversion = \"0.1.0\"\n",
            ),
            ("rust/new/tests/first.rs", "#[test]\nfn first() {}\n"),
        ],
        NOTHING,
    );
    assert!(ran.outputs["rust-packages"].contains("new-crate"));
}

#[test]
fn a_changed_selector_that_selects_less_does_not_select_less() {
    let ran = select(true, true, &[RUST_CHANGE, SELECTOR_CHANGE], NOTHING);
    assert!(ran.candidate_ran, "{}", ran.log);
    for suite in ["pytest", "rust"] {
        assert_eq!(ran.outputs[suite], "true", "{suite}: {}", ran.log);
    }
    assert_eq!(ran.outputs["rust-packages"], "plangraph-cli");
    assert_eq!(ran.outputs["tree-guard-mode"], "required");
    assert!(ran.log.contains("base and pull request programs; changed: rust/plangraph-cli/src/ci_select/selection.rs"), "{}", ran.log);
    // The summary speaks of the union, once.
    assert!(!ran.summary.contains("Rust lint"), "{}", ran.summary);
    assert_eq!(ran.summary.matches("Rust replay spike tests").count(), 1);
    assert_timed(&ran);
}

/// In the merge queue a full answer of the base program is final; only a suite it does not know
/// brings the pull request's program back. The pull request's own run always has both.
#[test]
fn a_full_answer_of_the_base_program_ends_the_queue_selection() {
    const WORKFLOW: &str = ".github/workflows/tests.yml";
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let current = fs::read_to_string(root.join(WORKFLOW)).unwrap();
    let newer = format!("{current}# ${{{{ steps.sel.outputs.new-suite }}}}\n");
    let report = format!("{NOTHING}new-suite=true\n");
    for (event, workflow, candidate) in [
        ("merge_group", &current, false),
        ("merge_group", &newer, true),
        ("pull_request", &current, true),
    ] {
        let change = [(WORKFLOW, workflow.as_str()), SELECTOR_CHANGE];
        let ran = select_on(event, true, true, &change, &report);
        assert_eq!(ran.candidate_ran, candidate, "{event}: {}", ran.log);
        assert_eq!(
            ran.outputs.contains_key("new-suite"),
            candidate,
            "{event}: {}",
            ran.log
        );
        if event == "merge_group" {
            for suite in SUITES {
                assert_eq!(ran.outputs[suite], "true", "{suite}: {}", ran.log);
            }
            assert_eq!(ran.outputs["full"], "true");
            assert_eq!(
                ran.log.contains("the pull request's program is not built"),
                !candidate
            );
        }
        assert_timed(&ran);
    }
}

#[test]
fn a_changed_dispatch_of_the_command_line_counts_as_the_selector() {
    let dispatch = ("rust/plangraph-cli/src/main.rs", "fn main() {}\n");
    let ran = select(true, true, &[dispatch], NOTHING);
    assert!(ran.candidate_ran, "{}", ran.log);
}

#[test]
fn a_changed_selector_may_select_more() {
    let report = NOTHING.replace("rust-spike=false", "rust-spike=true");
    let ran = select(true, true, &[RUST_CHANGE, SELECTOR_CHANGE], &report);
    assert_eq!(ran.outputs["rust-spike"], "true");
    assert_eq!(ran.outputs["rust"], "true");
}

/// A blank package list means the whole workspace. The step publishes it as empty, because later
/// conditions compare the raw output with ''.
#[test]
fn a_blank_package_list_is_published_as_empty() {
    for (written, published) in [(" ", ""), (" \t ", ""), ("owner", "owner")] {
        let report = format!("{NOTHING}rust-packages={written}\n");
        let ran = select(false, false, &[RUST_CHANGE], &report);
        assert_eq!(ran.outputs["rust-packages"], published, "{written:?}");
    }
}

/// A blank package list is no list for the scheduled baseline either; a named package is refused.
#[test]
fn the_scheduled_gate_reads_a_blank_package_list_as_none() {
    let dir = tempfile::tempdir().unwrap();
    let mut full = json!({"select": {"result": "success", "outputs": {"full": "true"}}});
    for suite in SUITES {
        full["select"]["outputs"][suite] = json!("true");
    }
    // The jobs a full run answers for beside the suites and the checks that always run.
    for job in SUITES
        .into_iter()
        .chain(ALWAYS)
        .chain(["rust-test", "postgres-fixtures"])
    {
        full[job] = json!({"result": "success"});
    }
    full["rust-postgres"] = json!({"result": "success"});
    for (packages, accepted) in [("", true), (" \t ", true), ("owner", false)] {
        full["select"]["outputs"]["rust-packages"] = json!(packages);
        let judged = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(dir.path())
            .args(["ci", "gate", "--event", "schedule"])
            .args(["--needs", &full.to_string()])
            .output()
            .unwrap();
        assert_eq!(judged.status.success(), accepted, "{packages:?} {judged:?}");
    }
}

#[test]
fn without_a_base_program_that_routes_the_step_is_as_before() {
    for (routes, program) in [(true, false), (false, true), (false, false)] {
        let ran = select(routes, program, &[RUST_CHANGE], NOTHING);
        assert!(ran.candidate_ran, "{routes} {program}: {}", ran.log);
        assert_eq!(ran.outputs["rust"], "false", "{routes} {program}");
        assert!(
            ran.log.contains("the pull request's program"),
            "{}",
            ran.log
        );
        assert_timed(&ran);
    }
}

/// The base program cannot read an option the pull request added: every suite runs.
#[test]
fn a_base_program_that_fails_leaves_no_suite_out() {
    let dir = tempfile::tempdir().unwrap();
    write_ready_script(
        dir.path(),
        "candidate",
        &format!(
            "#!/bin/sh\nprintf '{}' >> \"$GITHUB_OUTPUT\"\n",
            NOTHING.replace('\n', "\\n")
        ),
    );
    let output = dir.path().join("output");
    let out = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["ci", "select-by-base"])
        .arg(dir.path().join("candidate"))
        .args(["--", "ci", "select", "--an-option-of-the-pull-request"])
        .current_dir(dir.path())
        .env("GITHUB_OUTPUT", &output)
        .env_remove("GITHUB_STEP_SUMMARY")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let written = fs::read_to_string(output).unwrap();
    for suite in pg_worker_core::ci_docs_only::KEYS {
        assert!(written.contains(&format!("{suite}=true\n")), "{written}");
    }
    assert!(!written.contains("affected="), "{written}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("::warning::"));
}

#[test]
fn the_step_names_the_router_and_keeps_no_source_list_of_its_own() {
    let wf = workflow();
    let script = step_named(&wf["jobs"]["select"], SELECT).unwrap()["run"]
        .as_str()
        .unwrap();
    assert!(script.contains(&format!("git cat-file -e \"$BASE_SHA:{ROUTER}\"")));
    assert!(script.contains(r#"route=("$CI_BASE_POLICY" ci select-by-base)"#));
    assert!(script.contains(r#"env -u GH_TOKEN "${route[@]}" cargo run --quiet --locked --manifest-path rust/Cargo.toml -p plangraph-cli --bin plangraph -- ci select "${args[@]}""#));
    assert_eq!(script.matches("cargo ").count(), 1, "{script}");
    for source in [
        "ci_docs_only",
        "fast_check_packages",
        "writer_docs_map",
        "deploy_manifest",
    ] {
        assert!(!script.contains(source), "{source}");
    }
}
