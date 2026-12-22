/// Replay a queue candidate with each independently specified guard omitted in turn.
#[cfg(unix)]
#[test]
fn tree_guard_affected_merge_queue_requires_each_applicable_node() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    super::git(root, &["init", "-q"]);
    super::git(root, &["commit", "--allow-empty", "-qm", "base"]);
    super::write(root, "rust/example.rs", "fn fixture() {}\n");
    super::git(root, &["add", "."]);
    super::git(root, &["commit", "-qm", "candidate"]);
    let rev = |name| {
        let out = pg_worker_core::git_test_support::command(root)
            .args(["rev-parse", name])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let base = rev("HEAD^");
    let head = rev("HEAD");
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

/// A guarded affected path cannot pass if its suites otherwise select no tests.
#[test]
fn tree_guard_zero_suite_needs_pytest_result() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    super::git(root, &["init", "-q"]);
    super::git(root, &["commit", "--allow-empty", "-qm", "base"]);
    super::write(root, "docs/fixture.txt", "fixture\n");
    super::git(root, &["add", "."]);
    super::git(
        root,
        &["commit", "-qm", "non-text candidate with no suites"],
    );
    let sha = |rev| pg_worker_core::git::git(root, &["rev-parse", rev]).unwrap();
    let (base, head) = (sha("HEAD^"), sha("HEAD"));
    let selector = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root)
        .env_remove("GITHUB_OUTPUT")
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
    assert!(
        out.contains("tree-guard-mode=required\n") && out.contains("pytest=true\n"),
        "{out}"
    );
    let flags = out
        .lines()
        .map(|line| {
            let (key, value) = line.split_once('=').unwrap();
            (key.to_owned(), serde_json::json!(value))
        })
        .collect::<serde_json::Map<_, _>>();
    let mut needs = serde_json::json!({
        "select": {"result":"success", "outputs":flags},
        "scrub": {"result":"success"},
        "file-size": {"result":"success"},
        "new-code-lang": {"result":"success"},
        "changelog-docs": {"result":"success"}
    });
    for result in ["skipped", "success"] {
        needs["pytest"] = serde_json::json!({"result":result});
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .current_dir(root)
            .args([
                "ci",
                "gate",
                "--event",
                "pull_request",
                "--head",
                &head,
                "--base",
                &base,
                "--needs",
            ])
            .arg(needs.to_string())
            .output()
            .unwrap();
        assert_eq!(output.status.success(), result == "success", "{output:?}");
    }
}
