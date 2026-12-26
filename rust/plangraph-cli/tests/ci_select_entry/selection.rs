use super::write;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

pub(super) const SUITES: [&str; 7] = [
    "pytest",
    "pytest-postgres",
    "rust",
    "rust-worker",
    "rust-spike",
    "browser",
    "ui",
];

/// Decode workflow outputs after requiring a successful CLI exit.
fn selection(output: Output) -> BTreeMap<String, String> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| {
            let (key, value) = line.split_once('=').unwrap();
            (key.to_owned(), value.to_owned())
        })
        .collect()
}

/// Run the selector with an isolated output file and no inherited push revision.
pub(super) fn select(root: &Path, args: &[&str]) -> BTreeMap<String, String> {
    let output_path = root.join("selection.txt");
    std::fs::write(&output_path, "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root)
        .env_remove("GITHUB_SHA")
        .env_remove("GITHUB_STEP_SUMMARY")
        .env("GITHUB_OUTPUT", &output_path)
        .args(["ci", "select"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(std::fs::read(output_path).unwrap(), output.stdout);
    selection(output)
}

/// Only trusted landing evidence for this exact pushed tree can suppress the selected suites.
#[test]
fn ci_select_landing_evidence_only_skips_a_matching_push() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let tree = "a".repeat(40);
    let other = "b".repeat(40);
    let statuses = json!([
        {"id": 1, "context": "land-auth", "state": "success", "creator": {"id": 12},
         "description": "attempt fixture evidence run 77 attempt 2"},
        {"id": 2, "context": "ci-full", "state": "success",
         "description": format!("run 77 attempt 2 tree {tree}")}
    ]);
    write(root, "statuses.json", &statuses.to_string());
    let held = json!({"actions_caches": [{"ref": "refs/heads/main", "key": "rust-key"}]});
    write(root, "caches.json", &held.to_string());
    for (event, commit_tree, trusted, cache_key, skip) in [
        ("push", tree.as_str(), true, "rust-key", true),
        ("push", tree.as_str(), true, "evicted-key", false),
        ("push", other.as_str(), true, "rust-key", false),
        ("pull_request", tree.as_str(), true, "rust-key", false),
        ("push", tree.as_str(), false, "rust-key", false),
    ] {
        let mut args = vec![
            "--event",
            event,
            "--tree",
            commit_tree,
            "--statuses",
            "statuses.json",
            "--caches",
            "caches.json",
            "--cache-keys",
            cache_key,
        ];
        if trusted {
            args.extend(["--land-creator-id", "12"]);
        }
        args.extend(["--files", "src/module.py"]);
        let outputs = select(root, &args);
        assert_eq!(outputs["full"], "false");
        assert_eq!(outputs["affected"], "true");
        for suite in SUITES {
            assert_eq!(
                outputs[suite],
                (!skip && suite == "pytest").to_string(),
                "{event} {commit_tree} {trusted} {suite}"
            );
        }
        assert_eq!(
            outputs.get("tested").map(String::as_str),
            skip.then_some("true")
        );
        assert_eq!(
            outputs.get("evidence").map(String::as_str),
            skip.then_some("77 attempt 2")
        );
    }
}

/// Publish the same schema and credential policy selection to stdout and the workflow output.
#[test]
fn ci_select_input_assets_publish_the_expected_workflow_outputs() {
    let temp = tempfile::tempdir().unwrap();
    for (path, enabled) in [
        ("docs/schemas/examples/hosts.example.json", &["rust"][..]),
        (
            "src/plangraph/config/secret_paths.json",
            &["pytest", "pytest-postgres", "rust", "rust-worker"][..],
        ),
    ] {
        let outputs = select(temp.path(), &["--files", path]);
        assert_eq!(outputs.len(), SUITES.len() + 1);
        assert_eq!(outputs["full"], "false");
        for suite in SUITES {
            assert_eq!(
                outputs[suite],
                enabled.contains(&suite).to_string(),
                "{path} {suite}"
            );
        }
    }
}

/// The workflow's -p list contains workspace members even when a standalone crate changes.
#[test]
fn ci_select_workflow_packages_exclude_nested_standalone_crates() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    super::git(root, &["init", "-q"]);
    write(
        root,
        "rust/Cargo.toml",
        "[workspace]\nmembers = ['parent']\n",
    );
    write(
        root,
        "rust/parent/Cargo.toml",
        "[package]\nname = 'parent'\n",
    );
    write(
        root,
        "rust/parent/supervisor/Cargo.toml",
        "[workspace]\n[package]\nname = 'supervisor'\n",
    );
    for source in [
        "rust/parent/src/lib.rs",
        "rust/parent/supervisor/src/lib.rs",
    ] {
        write(root, source, "// baseline\n");
    }
    super::git(root, &["add", "."]);
    super::git(root, &["commit", "-qm", "base"]);
    for source in [
        "rust/parent/src/lib.rs",
        "rust/parent/supervisor/src/lib.rs",
    ] {
        write(root, source, "// changed\n");
    }
    super::git(root, &["add", "."]);
    super::git(root, &["commit", "-qm", "part"]);
    let outputs = select(
        root,
        &["--event", "push", "--base", "HEAD^", "--head", "HEAD"],
    );
    assert_eq!(outputs["rust"], "true");
    assert_eq!(outputs["rust-packages"], "parent");
}

/// A local PR merge with a fake forge that vouches for one completed dispatch of its head.
#[cfg(unix)]
pub(super) struct Dispatch {
    pub temp: tempfile::TempDir,
    pub base: String,
    pub head: String,
    pub blob: String,
    merge: String,
}

#[cfg(unix)]
impl Dispatch {
    /// `base_files` are committed with the workflow; `change` edits the tree into the PR head.
    pub(super) fn new(base_files: &[(&str, &str)], change: impl FnOnce(&Path)) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let workflow = ".github/workflows/tests.yml";
        let git = |args: &[&str]| {
            let output = super::git_command(root).args(args).output().unwrap();
            assert!(
                output.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        write(root, workflow, "fixture workflow\n");
        write(
            root,
            "deploy/ci-watch/matrix.toml",
            "[hosted]\nrust = 'rust'\n",
        );
        for (path, contents) in base_files {
            write(root, path, contents);
        }
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        write(root, "src/part.txt", "fixture change\n");
        change(root);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "part"]);
        let head = git(&["rev-parse", "HEAD"]);
        let tree = git(&["rev-parse", "HEAD^{tree}"]);
        let merge = git(&[
            "commit-tree",
            &tree,
            "-p",
            &base,
            "-p",
            &head,
            "-m",
            "fixture",
        ]);
        git(&["checkout", "-q", "--detach", &merge]);
        let blob = git(&["rev-parse", &format!("{base}:{workflow}")]);

        let run = json!({"id": 31, "run_number": 5, "run_attempt": 2, "check_suite_id": 29,
            "workflow_id": 4, "event": "workflow_dispatch", "head_sha": head, "path": workflow,
            "status": "completed", "conclusion": "success", "repository": {"id": 2},
            "head_repository": {"id": 2}, "actor": {"id": 3}, "triggering_actor": {"id": 3}});
        for (file, value) in [
            (
                "workflow.json",
                json!({"id": 4, "state": "active", "path": workflow}),
            ),
            (
                "runs.json",
                json!({"total_count": 1, "workflow_runs": [run]}),
            ),
            ("attempt.json", run),
            (
                "jobs.json",
                json!({"total_count": 1, "jobs": [{"id": 41, "name": "rust",
                "run_id": 31, "run_attempt": 2, "head_sha": head, "status": "completed", "conclusion": "success"}]}),
            ),
        ] {
            write(root, file, &value.to_string());
        }
        std::fs::create_dir(root.join("bin")).unwrap();
        pg_worker_core::executable_test_support::write_executable(
            root.join("bin/gh"),
            r#"#!/bin/sh
[ "$1" = api ] && [ "$2" = --hostname ] || exit 8
case "$4" in
  repos/example/project/actions/workflows/tests.yml) cat workflow.json ;;
  repos/example/project/actions/workflows/4/runs\?*) cat runs.json ;;
  repos/example/project/contents/.github/workflows/tests.yml\?*) cat blob.json ;;
  repos/example/project/actions/runs/31/attempts/2) cat attempt.json ;;
  repos/example/project/actions/runs/31/attempts/2/jobs\?*) cat jobs.json ;;
  *) exit 9 ;;
esac
"#,
        );
        Dispatch {
            temp,
            base,
            head,
            blob,
            merge,
        }
    }

    /// Run `ci reuse-full` while the forge serves `remote` as the dispatched workflow blob.
    pub(super) fn reuse(&self, remote: &str, env: &[(&str, &str)]) -> Output {
        let root = self.temp.path();
        let path = std::env::join_paths(
            std::iter::once(root.join("bin"))
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        write(
            root,
            "blob.json",
            &json!({"type": "file", "path": ".github/workflows/tests.yml", "sha": remote})
                .to_string(),
        );
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(root)
            .env("PATH", &path)
            .env("GH_TOKEN", "fixture")
            .env_remove("GITHUB_EVENT_NAME")
            .env_remove("GITHUB_BASE_REF")
            .envs(env.iter().copied())
            .args([
                "ci",
                "reuse-full",
                "--repo",
                "example/project",
                "--repo-id",
                "2",
                "--actor-id",
                "3",
                "--run-id",
                "30",
                "--base",
                &self.base,
                "--head",
                &self.head,
                "--merge",
                &self.merge,
                "--workflow-sha",
                &self.base,
            ])
            .output()
            .unwrap()
    }
}

/// Bind the real reuse command to a local merge and the workflow blob served by the API.
#[cfg(unix)]
#[test]
fn ci_select_dispatch_reuses_only_the_exact_workflow_from_gh() {
    let fixture = Dispatch::new(&[], |_| {});
    let blob = fixture.blob.clone();
    let outputs = selection(fixture.reuse(&blob, &[]));
    assert_eq!(outputs["full"], "true");
    assert_eq!(outputs["tested"], "true");
    assert_eq!(outputs["evidence"], format!("31 attempt 2 workflow {blob}"));
    assert!(SUITES.iter().all(|suite| outputs[*suite] == "false"));
    let refused = fixture.reuse(&"0".repeat(40), &[]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert!(String::from_utf8_lossy(&refused.stderr)
        .contains("dispatched workflow blob does not match"));
}

/// Require both hosted Rust jobs to use the selector and keep Unix hook tests off Windows.
#[test]
fn ci_select_rust_inputs_feed_the_linux_and_windows_workflow_jobs() {
    use saphyr::{LoadableYamlNode, SafelyIndex, Yaml};

    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let workflow = fs::read_to_string(checkout.join(".github/workflows/tests.yml")).unwrap();
    let documents = Yaml::load_from_str(&workflow).unwrap();
    let jobs = &documents[0]["jobs"];
    for (name, condition) in [
        ("rust", "needs.select.outputs.rust == 'true'"),
        ("rust-windows", concat!(
            "needs.select.outputs.windows-required == 'true' && needs.select.outputs.rust == 'true'",
            " && github.ref == 'refs/heads/main'",
            " && (github.event_name == 'schedule' || (github.event_name == 'workflow_dispatch' && inputs.full))"
        )),
    ] {
        assert_eq!(jobs[name]["needs"].as_str(), Some("select"));
        assert_eq!(jobs[name]["if"].as_str(), Some(condition));
    }
    let windows = jobs["rust-windows"]["steps"].as_vec().unwrap();
    assert!(!windows
        .iter()
        .filter_map(|step| step.get("run").and_then(Yaml::as_str))
        .any(|run| run.contains("pg-hook")));
    for path in ["rust/pg-hook/src/lib.rs", "rust/pg-hook/src/main.rs"] {
        let source = fs::read_to_string(checkout.join(path)).unwrap();
        assert!(
            source.contains("#[cfg(all(test, unix))]\nmod tests"),
            "{path}"
        );
    }
    let installer = fs::read_to_string(checkout.join("rust/pg-hook/tests/lesson_gate.rs")).unwrap();
    assert!(installer.contains(
        "#[cfg(unix)]\n#[test]\nfn session_installer_builds_copies_and_checksums_the_hook"
    ));
    let docs = fs::read_to_string(checkout.join("docs/rust-hooks.md")).unwrap();
    assert!(docs.contains("slice 1 is Unix-only"));
}
