use super::*;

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
