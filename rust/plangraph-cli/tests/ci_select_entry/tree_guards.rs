/// Replay a queue candidate with each independently specified guard omitted in turn.
#[cfg(unix)]
#[test]
fn tree_guard_affected_merge_queue_requires_each_applicable_node() {
    for (path, content, imports) in [
        ("rust/example.rs", "fn fixture() {}\n", true),
        (
            "tests/test_ordinary.py",
            "def test_ordinary():\n    assert True\n",
            true,
        ),
        ("docs/ordinary.txt", "unrelated change\n", false),
    ] {
        replay_omitted_guard(path, content, imports);
    }
}

/// Exercise an independently enumerated guard set for one exact candidate.
#[cfg(unix)]
fn replay_omitted_guard(path: &str, content: &str, imports: bool) {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    super::git(root, &["init", "-q"]);
    super::git(root, &["commit", "--allow-empty", "-qm", "base"]);
    super::write(root, path, content);
    super::git(root, &["add", "."]);
    super::git(root, &["commit", "-qm", "candidate"]);
    let rev = |name| pg_worker_core::git::git(root, &["rev-parse", name]).unwrap();
    let (base, head) = (rev("HEAD^"), rev("HEAD"));
    let rows = [
        ("test_spawner_utf8", "test_spawner_ast"),
        (
            "test_check_file_size",
            "test_malformed_batch_header_refuses",
        ),
        ("test_check_new_code_lang", "test_rust_crate_passes"),
        (
            "test_check_changelog_docs",
            "test_code_change_without_changelog_fails",
        ),
        (
            "test_spawner_import_guard",
            "test_rust_python_has_no_test_dependencies",
        ),
        (
            "test_spawner_import_guard",
            "test_no_bare_python_subprocesses",
        ),
    ];
    let probe = pg_worker_core::executable_test_support::write_ready_script(
        root, "pytest-fixture", "#!/bin/sh\nfor arg do\n case $arg in --junitxml=*) printf '%s' \"$REPORT\" > \"${arg#*=}\";; esac\ndone\n",
    );
    let receipt = root.join("guard-receipt");
    let run = |command: &str, report: &str| {
        let mut call = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"));
        call.current_dir(root)
            .env("REPORT", report)
            .args(["ci", command, "--base", &base, "--head", &head, "--receipt"])
            .arg(&receipt);
        if command == "run-tree-guards" {
            call.arg("--python").arg(&probe);
        }
        call.output().unwrap()
    };
    let cases: Vec<_> = rows
        .into_iter()
        .take(if imports { 6 } else { 4 })
        .map(|(module, name)| {
            format!("<testcase classname=\"tests.{module}\" name=\"{name}\"></testcase>")
        })
        .collect();
    for omitted in 0..=cases.len() {
        let report = cases
            .iter()
            .enumerate()
            .filter_map(|(i, row)| (i != omitted).then_some(row.as_str()))
            .collect::<String>();
        let output = run(
            "run-tree-guards",
            &format!("<testsuites><testsuite>{report}</testsuite></testsuites>"),
        );
        assert_eq!(
            output.status.success(),
            omitted == cases.len(),
            "{output:?}"
        );
        assert_eq!(receipt.exists(), omitted == cases.len());
    }
    assert!(run("verify-tree-guard-receipt", "").status.success());
    let mut recorded: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
    recorded["head"] = serde_json::json!(base);
    std::fs::write(&receipt, recorded.to_string()).unwrap();
    assert!(!run("verify-tree-guard-receipt", "").status.success());
}

/// Commit a candidate and build its gate input from the real selector.
fn select_guard_candidate(
    root: &std::path::Path,
    path: &str,
) -> (String, String, serde_json::Value) {
    super::git(root, &["init", "-q"]);
    super::git(root, &["commit", "--allow-empty", "-qm", "base"]);
    super::write(root, path, "fixture\n");
    super::git(root, &["add", "."]);
    super::git(root, &["commit", "-qm", "candidate"]);
    let sha = |rev| pg_worker_core::git::git(root, &["rev-parse", rev]).unwrap();
    let (base, head) = (sha("HEAD^"), sha("HEAD"));
    let selector = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root)
        .env_remove("GITHUB_OUTPUT")
        .env_remove("GITHUB_STEP_SUMMARY")
        .args([
            "ci",
            "select",
            "--event",
            "pull_request",
            "--base",
            &base,
            "--head",
            &head,
        ])
        .output()
        .unwrap();
    assert!(selector.status.success(), "{selector:?}");
    let out = String::from_utf8(selector.stdout).unwrap();
    let flags = out
        .lines()
        .map(|line| {
            let (key, value) = line.split_once('=').unwrap();
            (key.to_owned(), serde_json::json!(value))
        })
        .collect::<serde_json::Map<_, _>>();
    let needs = serde_json::json!({
        "select": {"result":"success", "outputs":flags},
        "scrub": {"result":"success"},
        "file-size": {"result":"success"},
        "new-code-lang": {"result":"success"},
        "changelog-docs": {"result":"success"}
    });
    (base, head, needs)
}

/// A guarded affected path cannot pass if its suites otherwise select no tests.
#[test]
fn tree_guard_zero_suite_needs_pytest_result() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let (base, head, mut needs) = select_guard_candidate(root, "docs/fixture.txt");
    assert_eq!(needs["select"]["outputs"]["tree-guard-mode"], "required");
    assert_eq!(needs["select"]["outputs"]["pytest"], "true");
    let gate = |event: &str, needs: &serde_json::Value| {
        std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(root)
            .args([
                "ci", "gate", "--event", event, "--head", &head, "--base", &base, "--needs",
            ])
            .arg(needs.to_string())
            .output()
            .unwrap()
    };
    for result in ["skipped", "success"] {
        needs["pytest"] = serde_json::json!({"result":result});
        let output = gate("pull_request", &needs);
        assert_eq!(output.status.success(), result == "success", "{output:?}");
    }
    for (name, value, refusal) in [
        ("tree-guard-mode", "off", "expected required"),
        ("tree-guard-mode", "text-only", "expected required"),
        ("base", head.as_str(), "used a different base"),
    ] {
        let mut forged = needs.clone();
        forged["select"]["outputs"][name] = serde_json::json!(value);
        let output = gate("pull_request", &forged);
        assert!(
            !output.status.success() && String::from_utf8_lossy(&output.stderr).contains(refusal),
            "{output:?}"
        );
    }
    let mut red = needs.clone();
    red["pytest"]["result"] = serde_json::json!("skipped");
    red["scrub"]["result"] = serde_json::json!("failure");
    let red = gate("pull_request", &red);
    let errors = String::from_utf8_lossy(&red.stderr);
    assert!(
        errors.contains("pytest: skipped") && errors.contains("scrub: failure"),
        "{errors}"
    );
    needs["select"]["outputs"]["tree-guard-mode"] = serde_json::json!("reused");
    needs["select"]["outputs"]["tested"] = serde_json::json!("true");
    let queue = gate("merge_group", &needs);
    assert!(
        !queue.status.success() && String::from_utf8_lossy(&queue.stderr).contains("cannot reuse"),
        "{queue:?}"
    );
}

/// The workflow supplies the normal gate's committed range through the environment.
#[test]
fn tree_guard_gate_reads_workflow_coordinates_for_text_only_pr() {
    let fixture = tempfile::tempdir().unwrap();
    let (base, head, needs) = select_guard_candidate(fixture.path(), "docs/fixture.md");
    assert_eq!(needs["select"]["outputs"]["tree-guard-mode"], "text-only");
    for (workflow_base, workflow_head, verdict) in [
        (&base[..], &head[..], "ci-gate: ok"),
        ("", &head, "expected required"),
        (&base, "", "expected required"),
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(fixture.path())
            .env("CI_TREE_GUARD_BASE", workflow_base)
            .env("CI_TREE_GUARD_HEAD", workflow_head)
            .args(["ci", "gate", "--event", "pull_request", "--needs"])
            .arg(needs.to_string())
            .output()
            .unwrap();
        let success = !workflow_base.is_empty() && !workflow_head.is_empty();
        assert_eq!(output.status.success(), success, "{output:?}");
        let diagnostic = if success {
            output.stdout
        } else {
            output.stderr
        };
        let diagnostic = String::from_utf8_lossy(&diagnostic);
        assert!(diagnostic.contains(verdict), "{diagnostic}");
    }
}

/// The dedicated process ignores job sharding and the real wrapper still runs siblings.
#[cfg(unix)]
#[test]
fn tree_guard_keeps_full_and_affected_invocations_distinct() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    super::git(root, &["init", "-q"]);
    super::git(root, &["commit", "--allow-empty", "-qm", "base"]);
    let guards = [
        ("spawner_utf8", "test_spawner_ast"),
        ("check_file_size", "test_malformed_batch_header_refuses"),
        ("check_new_code_lang", "test_rust_crate_passes"),
        (
            "check_changelog_docs",
            "test_code_change_without_changelog_fails",
        ),
        (
            "spawner_import_guard",
            "test_rust_python_has_no_test_dependencies",
        ),
        ("spawner_import_guard", "test_no_bare_python_subprocesses"),
    ];
    for (module, name) in guards {
        let file = format!("tests/test_{module}.py");
        let before = std::fs::read_to_string(root.join(&file)).unwrap_or_default();
        super::write(
            root,
            &file,
            &format!("{before}\ndef {name}():\n    assert True\n"),
        );
    }
    super::write(root, "tests/test_spawner_utf8.py",
        "def test_spawner_ast():\n    assert True\n\ndef test_spawner_ast_more():\n    assert True\n");
    let shard_fixture = r#"
import os
import pytest
from _split_ci_environment import shard_items

def pytest_collection_modifyitems(config, items):
    if os.environ.get("PYTEST_SHARD"):
        selected = shard_items(items, os.environ["PYTEST_SHARD"])
        config.hook.pytest_deselected(items=[item for item in items if item not in selected])
        items[:] = selected
    else:
        inherited = sorted(key for key in os.environ if key.startswith("PYTEST_SHARD"))
        assert not inherited, inherited
        if report := os.environ.get("FIXTURE_GUARD_COLLECTION"):
            with open(report, "w") as collection:
                collection.write("\n".join(item.nodeid for item in items))
"#;
    let conftest = std::fs::read_to_string(repo.join("tests/conftest.py"))
        .unwrap()
        .replace("\r\n", "\n");
    let (_, finish) = conftest.split_once("\ndef pytest_sessionfinish(").unwrap();
    let (finish, _) = finish.split_once("\n@").unwrap();
    super::write(
        root,
        "tests/conftest.py",
        &format!("{shard_fixture}\ndef pytest_sessionfinish({finish}\n"),
    );
    std::fs::write(
        root.join("tests/_split_ci_environment.py"),
        std::fs::read(repo.join("tests/_split_ci_environment.py")).unwrap(),
    )
    .unwrap();
    super::git(root, &["add", "."]);
    super::git(root, &["commit", "-qm", "candidate"]);
    let rev = |value| pg_worker_core::git::git(root, &["rev-parse", value]).unwrap();
    let (base, head) = (rev("HEAD^"), rev("HEAD"));
    let cli = |verb| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .current_dir(root)
            .args(["ci", verb, "--base", &base, "--head", &head]);
        command
    };
    let receipt = root.join("receipt.json");
    let collection = root.join("unsharded-collection");
    let probe = cli("run-tree-guards")
        .env("FIXTURE_GUARD_COLLECTION", &collection)
        .env("PYTEST_SHARD", "0/4")
        .env("PYTEST_SHARD_WORKERS", "4")
        .env("PYTEST_SHARD_DURATIONS_FILE", "missing-durations.json")
        .env(
            "PYTEST_SHARD_DURATIONS_OUT",
            fixture.path().join("unexpected-durations"),
        )
        .env(
            "PYTEST_SHARD_TELEMETRY_OUT",
            fixture.path().join("unexpected-telemetry"),
        )
        .env(
            "PYTEST_SHARD_SLOWEST_OUT",
            fixture.path().join("unexpected-slowest"),
        )
        .env("PYTEST_ADDOPTS", "--collect-only")
        .args(["--receipt", receipt.to_str().unwrap(), "--python"])
        .arg(super::test_python::command().get_program())
        .output()
        .unwrap();
    assert!(probe.status.success(), "{probe:?}");
    let result: serde_json::Value =
        serde_json::from_slice(&std::fs::read(receipt).unwrap()).unwrap();
    let observed = result["observed"].as_object().unwrap();
    assert_eq!(observed.len(), guards.len());
    let collection = std::fs::read_to_string(collection).unwrap();
    let collected: std::collections::BTreeSet<_> = collection.lines().collect();
    assert_eq!(collected, observed.keys().map(String::as_str).collect());
    assert!(!observed.contains_key("tests/test_spawner_utf8.py::test_spawner_ast_more"));
    let opts = cli("tree-guard-ids")
        .arg("--deselect-options")
        .output()
        .unwrap();
    assert!(opts.status.success(), "{opts:?}");
    let opts = String::from_utf8(opts.stdout).unwrap();
    for (full, guard_only) in [(false, false), (true, false), (false, true)] {
        let mut wrapper = super::test_python::command();
        wrapper
            .current_dir(root)
            .arg(repo.join("tools/affected_tests.py"))
            .arg("--root")
            .arg(root)
            .args([
                "--base",
                &base,
                "--run",
                "--loud",
                "-n",
                "0",
                "--within",
                "tests/test_check_file_size.py",
            ])
            .env_remove("PYTEST_SHARD")
            .env("PYTEST_ADDOPTS", format!("-v {}", opts.trim()));
        if guard_only {
            wrapper.env("PYTEST_SHARD", "0/1");
        } else {
            wrapper.arg("tests/test_spawner_utf8.py");
        }
        if full {
            wrapper.arg("--full").arg("--require-tests");
        } else {
            wrapper.args(["--local", "--files-only"]);
        }
        let output = wrapper.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            stdout.contains("\"reason\": \"full run\""),
            full,
            "{stdout}"
        );
        assert_eq!(
            stdout.contains("test_spawner_ast_more PASSED"),
            !guard_only,
            "{stdout}"
        );
        if guard_only {
            assert!(
                stdout.contains("1 deselected") && stdout.contains("AFFECTED rc=0"),
                "{stdout}"
            );
        }
        assert!(
            !stdout.contains("test_malformed_batch_header_refuses PASSED"),
            "{stdout}"
        );
    }
}
