use super::*;

/// Replay the protected legacy hook through the installed managed entry point.
#[test]
fn installed_hook_reuses_policy_for_the_changelog_warning() {
    let hook = include_str!("../../../../tools/hooks/pre-push");
    check_changelog_warning(
        hook,
        &[
            ("ordinary", true, "prepared changelog policy ran"),
            ("override", true, "prepared changelog policy ran"),
            (
                "docs-timeout",
                true,
                "warning: check-changelog-docs: command timed out",
            ),
            ("tampered", true, "missing or stale protected policy"),
            (
                "older-cli",
                true,
                "changelog and docs check skipped: installed plangraph lacks --changelog-docs",
            ),
        ],
    );
    let short_hook = hook.replacen("text=True, timeout=60)", "text=True, timeout=2)", 1);
    assert_ne!(hook, short_hook);
    check_changelog_warning(
        &short_hook,
        &[(
            "size-timeout",
            false,
            "pre-push: subprocess timeout: push refused",
        )],
    );
}

/// Exercise both policy paths through a checkout with the older Python advisory call.
#[test]
fn older_protected_hook_reuses_policy_without_exporting_the_checker() {
    let hook = include_str!("../../../../tools/hooks/pre-push");
    let old_call = r#"    r = subprocess.run(
        [PYTHON, str(CHANGELOG_DOCS), "--base", base, "--head", head, "--warn-only"],
        capture_output=True,
        text=True,
        timeout=60,
    )
    if r.stdout:
        sys.stderr.write(r.stdout)
    if r.stderr:
        sys.stderr.write(r.stderr)"#;
    let modern_call = hook
        .lines()
        .find(|line| line.contains("[\"plangraph\", \"pre-push-open-pr\", \"--changelog-docs\""))
        .unwrap();
    check_changelog_warning(
        &hook.replace(modern_call, old_call),
        &[
            ("ordinary", true, "prepared changelog policy ran"),
            (
                "unprepared-docs-timeout",
                true,
                "warning: check-changelog-docs: command timed out",
            ),
        ],
    );
}

/// Run the installed hook with policy and preflight stand-ins against a private remote.
fn check_changelog_warning(legacy: &str, scenarios: &[(&str, bool, &str)]) {
    let fixture = Fixture::with_legacy(
        legacy.as_bytes(),
        &[
            ("tools/preflight.py", b""),
            (
                "tools/check_file_size.py",
                include_bytes!("../../../../tools/check_file_size.py"),
            ),
            (
                "tools/check_changelog_docs.py",
                include_bytes!("../../../../tools/check_changelog_docs.py"),
            ),
        ],
    );
    let root = fixture.clone("clone \"quoted\"");
    write(&root.join("note.txt"), b"Fixture note.\n");
    run(&root, &["add", "note.txt"]);
    run(
        &root,
        &[
            "commit",
            "-qm",
            "note\n\nPlan-Item: plangraph:TEST\nWriter: codex/test",
        ],
    );
    writer_hooks::arm(&root, &fixture.registry, fixture.cargo()).unwrap();

    let policy = fixture.root.join("policy");
    write_ready_executable(
        &policy,
        b"#!/bin/sh\n[ \"$1\" = --check-changelog-docs ] || exit 98\n[ \"$PG_FIXTURE_SCENARIO\" != docs-timeout ] || exec sleep 120\nprintf 'prepared changelog policy ran\\n'\n",
    );
    let override_policy = fixture.root.join("override-policy");
    write_ready_executable(
        &override_policy,
        b"#!/bin/sh\nprintf 'caller policy ran\\n'\n",
    );
    let cargo_log = fixture.root.join("cargo.log");
    let push = |scenario: &str, override_policy: Option<&Path>| {
        fs::write(&cargo_log, []).unwrap();
        let mut push = fixture.push_command(&root);
        let (branch, cargo_calls) = if scenario == "unprepared-docs-timeout" {
            ("topic", "run\n")
        } else {
            ("batch", "build\n")
        };
        for key in ["PG_POLICY_BIN", "PG_CHANGELOG_DOCS_BIN"] {
            if let Some(policy) = override_policy {
                push.env(key, policy);
            } else {
                push.env_remove(key);
            }
        }
        let output = push
            .args([
                "push",
                "origin",
                &format!("HEAD:refs/heads/{branch}-{scenario}"),
            ])
            .env("PG_FIXTURE_CARGO_LOG", &cargo_log)
            .env("PG_FIXTURE_SCENARIO", scenario)
            .env("PG_FIXTURE_FOREIGN", fixture.root.join("foreign"))
            .env(
                "PG_FIXTURE_WRAPPER",
                root.join("tools/check_changelog_docs.py"),
            )
            .env("PG_FIXTURE_MANIFEST", root.join("rust/Cargo.toml"))
            .output()
            .unwrap();
        assert_eq!(
            fs::read_to_string(&cargo_log).unwrap(),
            cargo_calls,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    };
    for &(scenario, success, expected) in scenarios {
        let override_policy = (scenario == "override").then_some(override_policy.as_path());
        let output = push(scenario, override_policy);
        let diagnostics = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), success, "{diagnostics}");
        assert!(diagnostics.contains(expected), "{diagnostics}");
        if scenario == "older-cli" {
            assert_eq!(diagnostics.matches(expected).count(), 1, "{diagnostics}");
            assert!(!diagnostics.contains("prepared changelog policy ran"));
        }
        if success {
            assert!(String::from_utf8_lossy(&output.stdout).contains("wrapper checkout policy ran"));
        }
        for unexpected in ["caller policy ran", "tampered policy ran"] {
            assert!(!diagnostics.contains(unexpected), "{diagnostics}");
        }
    }
}
