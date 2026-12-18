use super::*;

/// Renaming a Python path requires the approved rename and cannot authorize prior edits.
#[test]
fn fix2_python_rename_attributes_boundary_lines_to_the_rename() {
    for (rename_decision, prior_edit, accepted) in [
        ("", false, false),
        ("\n\nPython-Edit: D-5912 fixture", false, true),
        ("\n\nPython-Edit: D-5912 fixture", true, false),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q"]);
        fs::create_dir(root.join("tools")).unwrap();
        fs::write(
            root.join("tools/new_code_allowlist.txt"),
            "existing.py | historical\n",
        )
        .unwrap();
        fs::write(
            root.join("tools/new_code_decisions_index.txt"),
            "D-5912 | OPERATOR\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("rust/pg-policy/src")).unwrap();
        fs::write(
            root.join("rust/pg-policy/src/line_policy.rs"),
            "// activation\n",
        )
        .unwrap();
        let initial = "# old first line\n# old second line\n# old third line\n";
        let source = root.join("existing.py");
        fs::write(&source, initial).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        let base = git(root, &["rev-parse", "HEAD"]);
        if prior_edit {
            fs::write(&source, format!("{initial}# unauthorized addition\n")).unwrap();
            git(root, &["commit", "-qam", "add a frozen line"]);
        }
        git(root, &["mv", "existing.py", "renamed.py"]);
        git(
            root,
            &["commit", "-qm", &format!("rename{rename_decision}")],
        );
        git(root, &["commit", "--allow-empty", "-qm", "later commit"]);
        let result = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
            .current_dir(root)
            .args(["--base", &base])
            .output()
            .unwrap();
        assert_eq!(result.status.success(), accepted, "{result:?}");
        if !accepted {
            assert!(String::from_utf8_lossy(&result.stdout).contains("Python lines are frozen"));
        }
    }
}

/// A later approval for a binary-classified file cannot authorize earlier surviving lines.
#[test]
fn binary_python_checks_all_surviving_line_origins() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("tools")).unwrap();
    fs::write(root.join("tools/new_code_allowlist.txt"), "").unwrap();
    fs::write(
        root.join("tools/new_code_decisions_index.txt"),
        "D-5912 | OPERATOR\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("rust/pg-policy/src")).unwrap();
    fs::write(
        root.join("rust/pg-policy/src/line_policy.rs"),
        "// activation\n",
    )
    .unwrap();
    fs::write(root.join(".gitattributes"), "*.py -diff\n").unwrap();
    let file = root.join("existing.py");
    fs::write(&file, "# base\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    fs::write(&file, "# base\n# unauthorized\n").unwrap();
    git(root, &["commit", "-qam", "add frozen line"]);
    fs::write(&file, "# base\n# unauthorized\n# approved\n").unwrap();
    git(
        root,
        &[
            "commit",
            "-qam",
            "approve a separate line\n\nPython-Edit: D-5912 fixture",
        ],
    );
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_pg-policy"))
            .current_dir(root)
            .args(["--base", &base])
            .output()
            .unwrap()
    };
    let result = check();
    assert!(!result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("Python lines are frozen"));
    fs::write(file, "# base\n# approved\n").unwrap();
    git(root, &["commit", "-qam", "delete unauthorized line"]);
    let repaired = check();
    assert!(repaired.status.success(), "{repaired:?}");
}

/// A repaired head is checked as a net diff, while surviving Python still needs authorization.
#[test]
fn repaired_python_history_passes_language_policy_and_native_fast_checks() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("tools")).unwrap();
    fs::write(root.join("tools/new_code_allowlist.txt"), "").unwrap();
    fs::write(
        root.join("tools/new_code_decisions_index.txt"),
        "D-5912 | OPERATOR\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("rust/pg-policy/src")).unwrap();
    fs::write(
        root.join("rust/pg-policy/src/line_policy.rs"),
        "// activation\n",
    )
    .unwrap();
    let python = root.join("existing.py");
    fs::write(&python, "# old\n# second\n# third\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pg-policy"))
            .current_dir(root)
            .args(args)
            .args(["--base", &base])
            .output()
            .unwrap()
    };

    fs::write(&python, "# old\n# second\n# third\n# refused\n").unwrap();
    git(root, &["commit", "-qam", "add a frozen line"]);
    assert!(!run(&[]).status.success());

    fs::write(
        &python,
        "subprocess.run([\"plangraph\", \"example\"], check=True)\n",
    )
    .unwrap();
    fs::write(root.join("example.rs"), "fn main() {}\n").unwrap();
    git(root, &["add", "."]);
    git(
        root,
        &["commit", "-qm", "port example\n\nPython-Edit: port example"],
    );
    for result in [run(&[]), run(&["--fast-check"])] {
        assert!(result.status.success(), "{result:?}");
    }

    fs::write(
        &python,
        "subprocess.run([\"plangraph\", \"example\"], check=True)\n# retained\n",
    )
    .unwrap();
    git(root, &["commit", "-qam", "add another frozen line"]);
    assert!(!run(&[]).status.success());
    fs::write(
        &python,
        "subprocess.run([\"plangraph\", \"example\"], check=True)\n# retained\n# approved\n",
    )
    .unwrap();
    git(
        root,
        &[
            "commit",
            "-qam",
            "approve a different edit\n\nPython-Edit: D-5912 allowed",
        ],
    );
    assert!(!run(&[]).status.success());
}

/// The legacy effort bridge meets the range-level port rule and scopes failure handling.
#[test]
fn review_effort_port_accepts_only_the_optional_rust_handoff() {
    let caller = r#"with __import__("contextlib").suppress(KeyError, TypeError, ValueError, OSError, __import__("subprocess").SubprocessError): record["effort_decision"] = __import__("subprocess").run(["plangraph", "review-effort-annotation", record["role"], card["effort_decision"]], capture_output=True, encoding="utf-8", check=True, timeout=10).stdout.strip()"#;
    for (line, capability, accepted) in [
        (caller.to_owned(), "review-effort-annotation", true),
        (
            caller.replace("review-effort-annotation", "other-capability"),
            "other-capability",
            false,
        ),
        (
            caller.replace("record[\"effort_decision\"] =", "record[\"role\"] ="),
            "review-effort-annotation",
            false,
        ),
        (
            format!("{caller}; do_something_else()"),
            "review-effort-annotation",
            false,
        ),
    ] {
        let trailer = format!("Python-Edit: port {capability}");
        let result = line_edit("existing.py", &format!("{line}\n"), &trailer, "");
        assert_eq!(result.status.success(), accepted, "{line}: {result:?}");
    }
}
