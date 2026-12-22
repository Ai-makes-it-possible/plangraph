//! Replay docs-only selection and the base-pinned verdict against real Git commits.
use super::{json, step_named, workflow};
use pg_worker_core::executable_test_support::write_executable;
use std::path::Path;
use std::process::Command;

/// Use the real selector binary with the same inputs as a manual dispatch on main.
fn dispatch_selection(root: &Path, head: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root)
        .env("GITHUB_OUTPUT", root.join("selection"))
        .args([
            "ci",
            "select",
            "--event",
            "workflow_dispatch",
            "--head-ref",
            "main",
            "--base",
            "",
            "--head",
            head,
        ])
        .output()
        .unwrap()
}

/// Build Git parents for a dispatch fixture and return the requested command's stdout.
fn git(root: &Path, args: &[&str]) -> String {
    let out = pg_worker_core::git_test_support::command(root)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Resolve from the dispatched merge, even after the main ref advances.
#[test]
fn main_dispatch_uses_the_event_heads_first_parent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-qb", "main"]);
    git(root, &["commit", "--allow-empty", "-qm", "root"]);
    git(root, &["checkout", "-qb", "side"]);
    git(root, &["commit", "--allow-empty", "-qm", "second parent"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["commit", "--allow-empty", "-qm", "first parent"]);
    let parent = git(root, &["rev-parse", "HEAD"]);
    git(
        root,
        &["merge", "--no-ff", "-qm", "dispatched merge", "side"],
    );
    let head = git(root, &["rev-parse", "HEAD"]);
    git(root, &["commit", "--allow-empty", "-qm", "main advances"]);
    let selection = dispatch_selection(root, &head);
    assert!(selection.status.success(), "{selection:?}");
    let outputs = std::fs::read_to_string(root.join("selection")).unwrap();
    assert!(
        outputs.lines().any(|line| line == format!("base={parent}")),
        "{outputs}"
    );
    assert!(
        outputs.lines().any(|line| line == "affected=true"),
        "{outputs}"
    );
}

/// A root commit refuses selection and publishes only the explicit empty base.
#[test]
fn main_dispatch_refuses_a_head_without_a_first_parent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-qb", "main"]);
    git(root, &["commit", "--allow-empty", "-qm", "root"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    let selection = dispatch_selection(root, &head);
    assert!(!selection.status.success(), "{selection:?}");
    assert!(
        String::from_utf8_lossy(&selection.stderr).contains("first parent"),
        "{selection:?}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("selection")).unwrap(),
        "base=\n"
    );
}

/// The workflow gives a refused main dispatch its own check context.
#[test]
fn completion_batch_main_dispatch_refusal_cannot_publish_ci_gate() {
    main_dispatch_refuses_a_head_without_a_first_parent();
    let workflow = workflow();
    let gate = &workflow["jobs"]["ci-gate"];
    assert_eq!(gate["if"], "${{ always() }}");
    let display_name = gate["name"].as_str().unwrap();
    assert!(
        display_name.contains(concat!(
            "github.event_name == 'workflow_dispatch' && github.ref_name == 'main' && ",
            "needs.select.result != 'success' && needs.select.outputs.base == '' && ",
            "'ci-dispatch-refused' || 'ci-gate'"
        )),
        "the failed selector would still produce the protected check: {display_name}"
    );
}

/// All range guards on a main dispatch consume the resolved base instead of a moving ref.
#[test]
fn main_dispatch_pins_the_policy_guard_ranges() {
    let workflow = workflow();
    for (job, variable) in [
        ("file-size", "FILESIZE_REQUIRE_BASE"),
        ("new-code-lang", "NEWCODE_BASE"),
        ("changelog-docs", "CHANGELOG_BASE"),
    ] {
        assert!(super::steps(&workflow["jobs"][job]).iter().any(|step| {
            step["env"][variable].as_str().is_some_and(|value| {
                value.contains("github.event_name == 'workflow_dispatch' && github.ref_name == 'main' && needs.select.outputs.base")
            })
        }), "{job} must read the dispatched commit's resolved parent");
    }
}

/// The language gate consumes the exact comparison base in a merge group.
#[test]
fn merge_group_pins_new_code_language_range() {
    let workflow = workflow();
    let base = super::steps(&workflow["jobs"]["new-code-lang"])
        .into_iter()
        .find_map(|step| step["env"]["NEWCODE_BASE"].as_str())
        .unwrap();
    assert!(
        base.starts_with("${{ github.event.merge_group.base_sha || "),
        "{base}"
    );
}

/// Every selection mode preserves the explicit base in the Actions output file.
#[test]
fn selector_publishes_the_explicit_base_across_output_paths() {
    let fixture = tempfile::tempdir().unwrap();
    let file = fixture.path().join("outputs");
    for (base, flags, success) in [
        (
            "",
            &["--event", "workflow_dispatch", "--head-ref", "feature"][..],
            true,
        ),
        (
            "",
            &["--event", "workflow_dispatch", "--head-ref", "batch/demo"],
            true,
        ),
        ("", &["--full"], true),
        ("fixture-base", &["--full"], true),
        ("", &["--json"], true),
        ("fixture-base", &["--json"], true),
        (
            "",
            &["--event", "pull_request", "--labels", "not-json"],
            false,
        ),
        (
            "fixture-base",
            &["--event", "pull_request", "--labels", "not-json"],
            false,
        ),
        (
            "fixture-base",
            &["--event", "push", "--land-creator-id", "not-an-id"],
            false,
        ),
        (
            "fixture-base",
            &[
                "--event",
                "pull_request",
                "--base-ref",
                "main",
                "--head-ref",
                "land/train-fixture",
                "--run-id",
                "not-an-id",
            ],
            false,
        ),
    ] {
        std::fs::write(&file, "").unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(fixture.path())
            .env("GITHUB_OUTPUT", &file)
            .args(["ci", "select", "--base", base])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), success, "{flags:?}: {result:?}");
        let outputs = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            outputs
                .lines()
                .filter(|line| line.starts_with("base="))
                .collect::<Vec<_>>(),
            [format!("base={base}")],
            "{flags:?}: {outputs}"
        );
        if flags == ["--json"] {
            assert!(serde_json::from_slice::<serde_json::Value>(&result.stdout)
                .unwrap()
                .is_object());
        } else if success {
            assert_eq!(outputs.as_bytes(), result.stdout);
        }
    }
}

/// Exercise the Git probe and gate for both pull requests and queue candidates.
pub(super) fn replay() {
    let workflow = workflow();
    let jobs = &workflow["jobs"];
    let probe = step_named(&jobs["select"], "Classify docs-only changes").unwrap();
    let gate = step_named(&jobs["ci-gate"], "Gate").unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let git = |args: &[&str]| {
        let out = pg_worker_core::git_test_support::command(root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "legacy base"]);
    let legacy = git(&["rev-parse", "HEAD"]);
    let policy = "rust/plangraph-cli/src/ci_select";
    std::fs::create_dir_all(root.join(policy)).unwrap();
    for file in ["docs-only.patterns", "rust-inputs.txt"] {
        let path = std::path::Path::new(policy).join(file);
        write_executable(
            root.join(&path),
            std::fs::read(super::root().join(path)).unwrap(),
        );
    }
    let commit = |message| {
        git(&["add", "."]);
        git(&["commit", "-qm", message]);
        git(&["rev-parse", "HEAD"])
    };
    let base = commit("base policy");
    for file in [
        "docs/specs/sub/plan.md",
        "docs/specs/sub/plan.tsv",
        "docs/specs/sub/plan.card.yaml",
        "changelog.d/plan.md",
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "docs\n").unwrap();
    }
    let docs = commit("docs only");
    // D-7478: the decisions index is text; new-code-lang, which reads it, stays on the short route.
    std::fs::create_dir_all(root.join("tools")).unwrap();
    std::fs::write(root.join("tools/new_code_decisions_index.txt"), "index\n").unwrap();
    let indexed = commit("decisions index");
    std::fs::write(root.join("tools/new_code_allowlist.txt"), "allow\n").unwrap();
    let allowlisted = commit("allowlist");
    git(&["checkout", "--detach", &docs]);
    std::fs::write(root.join("code.rs"), "fn main() {}\n").unwrap();
    let rust = commit("mixed Rust");
    std::fs::remove_file(root.join("code.rs")).unwrap();
    std::fs::write(root.join("code.py"), "pass\n").unwrap();
    let python = commit("mixed Python");
    git(&["checkout", "--detach", &rust]);
    git(&["mv", "code.rs", "docs/specs/renamed.md"]);
    let into_docs = commit("rename code into docs");
    git(&["mv", "docs/specs/renamed.md", "code.rs"]);
    let out_of_docs = commit("rename docs into code");
    let mut rejected = Vec::new();
    for path in include_str!("../../src/ci_select/rust-inputs.txt")
        .lines()
        .filter(|path| path.starts_with("docs/specs/") || path.starts_with("changelog.d/"))
        .chain([
            "docs/specs/code.rs",
            "changelog.d/README.md",
            "changelog.d/nested/plan.md",
            ".docs-map",
            "docs-map.d/plan.map",
        ])
    {
        git(&["checkout", "--detach", &docs]);
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "input\n").unwrap();
        rejected.push(commit(path));
    }
    let output = root.join("github-output");
    for event in ["pull_request", "merge_group"] {
        for (base, head, docs_only) in [
            (&base, &docs, true),
            (&base, &indexed, true),
            (&docs, &indexed, true),
            (&indexed, &allowlisted, false),
            (&base, &rust, false),
            (&base, &python, false),
            (&rust, &into_docs, false),
            (&into_docs, &out_of_docs, false),
            (&base, &base, false),
            (&legacy, &docs, false),
        ]
        .into_iter()
        .chain(rejected.iter().map(|head| (&docs, head, false)))
        {
            std::fs::write(&output, "").unwrap();
            let result = Command::new("bash")
                .args(["-e", "-c", probe["run"].as_str().unwrap()])
                .current_dir(root)
                .env("EVENT", event)
                .env("BASE_SHA", base)
                .env("HEAD_SHA", head)
                .env("GITHUB_OUTPUT", &output)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            let proof = std::fs::read_to_string(&output).unwrap();
            assert_eq!(
                proof,
                if docs_only {
                    format!("base={base}\nhead={head}\n")
                } else {
                    String::new()
                }
            );
        }
        let policy_jobs = ["scrub", "file-size", "new-code-lang", "changelog-docs"];
        for (base, head, claim, skipped_job, passes) in [
            (&base, &docs, &docs, None, true),
            (&base, &indexed, &indexed, None, true),
            (&base, &indexed, &indexed, Some("new-code-lang"), false),
            (&indexed, &allowlisted, &allowlisted, None, false),
            (&base, &docs, &rust, None, false),
            (&base, &rust, &docs, None, false),
            (&base, &python, &python, None, false),
            (&rust, &into_docs, &into_docs, None, false),
            (&into_docs, &out_of_docs, &out_of_docs, None, false),
        ]
        .into_iter()
        .chain(policy_jobs.map(|job| (&base, &docs, &docs, Some(job), false)))
        .chain(rejected.iter().map(|head| (&docs, head, head, None, false)))
        {
            let mut needs = json!({
                "select": {"result": "success", "outputs": {"base": base, "docs-only-head": claim}},
            });
            for job in policy_jobs {
                let result = if skipped_job == Some(job) {
                    "skipped"
                } else {
                    "success"
                };
                needs[job] = json!({"result": result});
            }
            let result = Command::new("bash")
                .args(["-c", gate["run"].as_str().unwrap()])
                .current_dir(root)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("CI_BASE_POLICY", env!("CARGO_BIN_EXE_plangraph"))
                .env("NEEDS_JSON", needs.to_string())
                .env("EVENT", event)
                .env("BASE_SHA", base)
                .env("HEAD_SHA", head)
                .env("PR_BASE_REF", "main")
                .env("PR_HEAD_REF", "land/train-fixture")
                .env("PR_LABELS", "[]")
                .env("SELECT_DOCS_ONLY_HEAD", claim)
                .output()
                .unwrap();
            assert_eq!(
                result.status.success(),
                passes,
                "{event} {head}: {result:?}"
            );
        }
    }
}
