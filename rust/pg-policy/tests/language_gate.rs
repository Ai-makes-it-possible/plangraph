use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
fn git(root: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(root)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Binary prefixes stay exempt even when their first line resembles a script.
#[test]
fn binary_prefixes_are_classified_before_their_interpreters() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("tools")).unwrap();
    fs::write(root.join("tools/new_code_allowlist.txt"), "").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    fs::write(root.join("binary-shell"), b"#!/bin/sh\n\xff").unwrap();
    fs::write(root.join("binary-python"), b"#!/usr/bin/env python3\n\xff").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "add binary data"]);
    let output = Command::new(env!("CARGO_BIN_EXE_pg-policy"))
        .current_dir(root)
        .args(["--base", &base])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}
fn check(reason: Option<&str>, remove: bool, forged: bool) -> Output {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("tools")).unwrap();
    fs::write(
        root.join("tools/new_code_allowlist.txt"),
        "old.py | historical\n",
    )
    .unwrap();
    fs::write(
        root.join("tools/new_code_decisions_index.txt"),
        "D-5912 | OPERATOR\nD-5840 | OPERATOR\nD-5830 | OPERATOR\nD-5999 | ROUTER\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    let entry = reason
        .map(|r| format!("new.py | {r}\n"))
        .unwrap_or_default();
    fs::write(
        root.join("tools/new_code_allowlist.txt"),
        if remove {
            entry
        } else {
            format!("old.py | historical\n{entry}")
        },
    )
    .unwrap();
    if forged {
        fs::write(
            root.join("tools/new_code_decisions_index.txt"),
            "D-5999 | OPERATOR\n",
        )
        .unwrap();
    }
    if reason.is_some() {
        fs::write(root.join("new.py"), "print('new')\n").unwrap();
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "change"]);
    Command::new(env!("CARGO_BIN_EXE_pg-policy"))
        .current_dir(root)
        .args(["--base", &base])
        .output()
        .unwrap()
}
#[test]
fn added_allowlist_requires_base_operator_authority() {
    for reason in [
        "D-5840",
        "OPERATOR D-5830",
        "OPERATOR D-5999",
        "no decision",
        "D-59120",
    ] {
        let result = check(Some(reason), false, false);
        assert!(!result.status.success(), "{reason}");
    }
    assert!(check(Some("OPERATOR D-5912"), false, false)
        .status
        .success());
    assert!(check(None, true, false).status.success());
    assert!(!check(Some("OPERATOR D-5999"), false, true).status.success());
}

#[test]
fn native_range_uses_the_admitted_base_for_language_and_authority() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    let tools = root.join("tools");
    fs::create_dir(&tools).unwrap();
    let allowlist = tools.join("new_code_allowlist.txt");
    let index = tools.join("new_code_decisions_index.txt");
    fs::write(&allowlist, "").unwrap();
    fs::write(&index, "").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "main before the decision"]);
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);

    fs::write(&allowlist, "inherited.py | D-7201\n").unwrap();
    fs::write(&index, "D-7201 | OPERATOR\n").unwrap();
    git(root, &["commit", "-qam", "admitted train"]);
    let pin = "refs/plangraph/native/run-policy-fixture/base";
    git(root, &["update-ref", pin, "HEAD"]);
    git(root, &["commit", "--allow-empty", "-qm", "writer head"]);

    let native = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-policy"));
        command
            .current_dir(root)
            .env("CLASS_SEARCH_BASE", pin)
            .env_remove("NEWCODE_BASE");
        command
    };
    let result = native().output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    for result in [
        native().env_remove("CLASS_SEARCH_BASE").output().unwrap(),
        native()
            .env("NEWCODE_BASE", "origin/main")
            .output()
            .unwrap(),
        native().args(["--base", "origin/main"]).output().unwrap(),
    ] {
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout)
            .contains("tools/new_code_allowlist.txt:1: added entry needs an OPERATOR D-id"));
    }

    fs::write(&index, "D-7201 | OPERATOR\nD-7202 | OPERATOR\n").unwrap();
    fs::write(&allowlist, "inherited.py | D-7201\nnew.py | D-7202\n").unwrap();
    git(
        root,
        &["commit", "-qam", "writer adds a decision and exception"],
    );
    let result = native().output().unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout)
        .contains("tools/new_code_allowlist.txt:2: added entry needs an OPERATOR D-id"));
}

/// Exercise the proposed edit with the line gate installed in the base.
fn line_edit(path: &str, replacement: &str, trailer: &str, allowlist: &str) -> Output {
    line_edit_with_base(path, "", replacement, trailer, allowlist, true)
}

/// Exercise the proposed edit with a base before or after the gate installation.
fn line_edit_with_base(
    path: &str,
    header: &str,
    replacement: &str,
    trailer: &str,
    allowlist: &str,
    installed_in_base: bool,
) -> Output {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("tools")).unwrap();
    fs::write(root.join("tools/new_code_allowlist.txt"), allowlist).unwrap();
    fs::write(
        root.join("tools/new_code_decisions_index.txt"),
        "D-5912 | OPERATOR\nD-5999 | ROUTER\n",
    )
    .unwrap();
    fs::write(
        root.join(path),
        format!("{header}# old\n# second\n# third\n"),
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let before_install = git(root, &["rev-parse", "HEAD"]);
    fs::write(
        root.join(path),
        format!("{header}# inherited\n# second\n# third\n"),
    )
    .unwrap();
    git(root, &["commit", "-qam", "finished before the freeze"]);
    fs::create_dir_all(root.join("rust/pg-policy/src")).unwrap();
    fs::write(
        root.join("rust/pg-policy/src/line_policy.rs"),
        "// activation\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "install changed-line gate"]);
    let base = if installed_in_base {
        git(root, &["rev-parse", "HEAD"])
    } else {
        before_install
    };
    fs::write(root.join(path), format!("{header}{replacement}")).unwrap();
    git(root, &["commit", "-qam", &format!("edit\n\n{trailer}")]);
    Command::new(env!("CARGO_BIN_EXE_pg-policy"))
        .current_dir(root)
        .args(["--base", &base])
        .output()
        .unwrap()
}

#[test]
fn the_installing_range_does_not_enforce_the_changed_line_gate() {
    let result = line_edit_with_base(
        "existing.py",
        "",
        "# changed\n# second\n# third\n",
        "",
        "",
        false,
    );
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn added_lines_in_existing_blocked_languages_are_checked() {
    for path in ["existing.py", "existing.sh", "existing.js"] {
        let result = line_edit(path, "# changed\n# second\n# third\n", "", "");
        assert!(!result.status.success(), "{path}: policy accepted the edit");
        assert!(String::from_utf8_lossy(&result.stdout).contains(path));
    }
    assert!(line_edit("existing.py", "# second\n", "", "")
        .status
        .success());
}

#[test]
fn python_additions_require_a_base_decision_or_a_declared_rust_port() {
    let rust_call = "subprocess.run([\"plangraph\", \"example\"], check=True)\n";
    for (replacement, trailer, accepted) in [
        ("# arbitrary replacement\n", "", false),
        (
            "# arbitrary replacement\n",
            "Python-Edit: port example",
            false,
        ),
        (rust_call, "Python-Edit: port example", true),
        (
            "subprocess.run(['plangraph', 'example', case_id], check=True)\n# second\n# third\n",
            "Python-Edit: port example",
            true,
        ),
        (
            "# inherited\n# second\n# third\nsubprocess.run(['plangraph', 'example'], check=True)\n",
            "Python-Edit: port example",
            false,
        ),
        (
            "return subprocess.run(['plangraph', 'example', case_id], input=payload, check=True)\n",
            "Python-Edit: port example",
            true,
        ),
        (
            "return json.loads(run([plangraph_command(), 'example'], input=payload).stdout)\n",
            "Python-Edit: port example",
            true,
        ),
        (
            "return json.loads(subprocess.run(['plangraph', 'example', os.fspath(path)], input=payload, encoding='utf-8', capture_output=True, check=True, timeout=10).stdout)\n",
            "Python-Edit: port example",
            true,
        ),
        (
            "env['result'] = subprocess.run(['plangraph', 'example', head], input=json.dumps(placement, default=str), capture_output=True, text=True, check=True, timeout=10).stdout.strip()\n",
            "Python-Edit: port example",
            true,
        ),
        (
            "if placement := placement or (json.loads(subprocess.run(['plangraph', 'example', head, REF_PREFIX], capture_output=True, check=True, timeout=10).stdout) if head else None):\n",
            "Python-Edit: port example",
            true,
        ),
        (
            "if not record.get('review_checkout') or getattr((await asyncio.gather(asyncio.to_thread(__import__('subprocess').run, ['plangraph', 'example', record.get('role') or '', getattr(service.runner.jobs.get(record.get('job_id')), 'status', ''), str(service._path(run_id).with_name('cancelled'))], timeout=30, capture_output=True), return_exceptions=True))[0], 'returncode', 1) != 0: task.cancel()\n",
            "Python-Edit: port example",
            true,
        ),
        (
            "return subprocess.run(['plangraph', 'example', make_payload()], check=True)\n",
            "Python-Edit: port example",
            false,
        ),
        (
            "return json.loads(run([plangraph_command(), 'elsewhere'], input=payload).stdout)\n",
            "Python-Edit: port example",
            false,
        ),
        (rust_call, "", false),
        (
            "# replacement\n",
            "Python-Edit: D-5999 router proposal",
            false,
        ),
        (
            "# replacement\n",
            "Python-Edit: D-5912 operator correction",
            true,
        ),
    ] {
        let result = line_edit("existing.py", replacement, trailer, "");
        assert_eq!(result.status.success(), accepted, "{trailer}: {result:?}");
    }
}

/// A port can forward runtime arguments while preserving the declared invocation.
#[test]
fn python_port_accepts_runtime_arguments_in_a_single_call() {
    let trailer = "Python-Edit: port example";
    for (line, accepted) in [
        (
            r#"subprocess.run(["plangraph", "example", item_key, "--json"], check=True)"#,
            true,
        ),
        (
            r#"return subprocess.run(['plangraph', 'example', args.path, f"--key={item_key}", *sys.argv[1:]], check=True)"#,
            true,
        ),
        (
            r#"subprocess.run(["other", "example", item_key], check=True)"#,
            false,
        ),
        (
            r#"subprocess.run(["plangraph", "other", item_key], check=True)"#,
            false,
        ),
        (
            r#"subprocess.run(["plangraph", "example", item_key], check=True, shell=True)"#,
            false,
        ),
        (
            r#"subprocess.run(["plangraph", "example", item_key], check=True); run_other()"#,
            false,
        ),
        (
            r#"subprocess.run(["plangraph", "example", run_other()], check=True)"#,
            false,
        ),
        (
            r#"return json.loads(subprocess.run(["plangraph", "example"], input=payload, input=other).stdout)"#,
            false,
        ),
        (
            r#"return json.loads(subprocess.run(["plangraph", "example"], input=payload).stdout + subprocess.run(["plangraph", "example"]).stdout)"#,
            false,
        ),
        (
            "subprocess.run([\"plangraph\", \"example\"], check=True)\n# another addition",
            false,
        ),
    ] {
        let result = line_edit("existing.py", &format!("{line}\n"), trailer, "");
        assert_eq!(result.status.success(), accepted, "{line}: {result:?}");
    }
}

#[test]
fn non_python_line_edits_can_use_a_base_operator_allowlist_entry() {
    assert!(line_edit("existing.sh", "# changed\n", "", "")
        .status
        .success());
    let result = line_edit(
        "existing.js",
        "# changed\n# second\n# third\n",
        "",
        "existing.js | D-5912 approved exception\n",
    );
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn modified_scripts_are_checked_by_their_committed_shebang() {
    for (path, shebang, rule) in [
        ("existing", "#!/usr/bin/env python3\n", "D-7207"),
        ("existing.txt", "#!/usr/bin/env -S python3 -I\n", "D-7207"),
        ("existing", "#!/bin/sh\n", "D-4691"),
        ("existing.txt", "#!/usr/bin/env node\n", "D-4691"),
    ] {
        let result = line_edit_with_base(
            path,
            shebang,
            "# changed\n# second\n# third\n",
            "",
            "",
            true,
        );
        let diagnostic = String::from_utf8_lossy(&result.stdout);
        assert!(
            !result.status.success() && diagnostic.contains(rule),
            "{path}: {diagnostic}"
        );
    }
    let python = "#!/usr/bin/env python3\n";
    assert!(
        !line_edit_with_base("existing", python, "# changed\n", "", "", true)
            .status
            .success()
    );
    assert!(
        line_edit_with_base("existing", python, "# second\n", "", "", true)
            .status
            .success()
    );
    assert!(
        line_edit("existing", "# changed\n# second\n# third\n", "", "")
            .status
            .success()
    );
}

#[path = "language_gate/repaired_history.rs"]
mod repaired_history;
