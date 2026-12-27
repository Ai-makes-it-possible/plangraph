#![cfg(unix)]
use std::path::Path;
use std::process::Output;

/// Isolate the fixture from the managed writer invoking its test suite.
fn fixture_git(root: &Path) -> std::process::Command {
    let mut command = pg_worker_core::git_test_support::command(root);
    command
        .env_remove("PG_WRITER_PLAN_ITEMS")
        .env_remove("PG_WRITER_LANGUAGE_BASE")
        .env_remove("PG_WRITER_LANGUAGE_REFUSAL")
        .env_remove("PG_WRITER_MODEL")
        .env_remove("PG_WRITER_RUN_ID")
        .env_remove("PLANGRAPH_SCRUB_WORDS")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
    command
}

/// Run Git with the fixture's hook and environment.
fn git(root: &Path, args: &[&str]) -> Output {
    fixture_git(root).args(args).output().unwrap()
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    assert!(git(dir.path(), &["init", "-b", "main"]).status.success());
    let tools = dir.path().join("tools");
    std::fs::create_dir(&tools).unwrap();
    let hooks = tools.join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    pg_worker_core::executable_test_support::write_ready_executable(
        hooks.join("commit-msg"),
        std::fs::read(env!("CARGO_BIN_EXE_commit-msg")).unwrap(),
    );
    assert!(git(
        dir.path(),
        &["config", "core.hooksPath", hooks.to_str().unwrap()]
    )
    .status
    .success());
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ci_commit_gate.py"),
        tools.join("ci_commit_gate.py"),
    )
    .unwrap();
    dir
}

#[test]
fn real_commits_share_the_ci_trailer_rules() {
    let dir = repo();
    for (message, diagnostic) in [
        ("x", "missing Writer trailer"),
        (
            "x\n\nWriter: codex\n# retained body",
            "missing Writer trailer",
        ),
        ("x\n\nWriter: ", "malformed Writer trailer"),
        ("x\n\nHand-edit: reason", "malformed Hand-Edit trailer"),
        ("x\n\nWriter: codex\nChangelog: skip", "malformed Changelog"),
        (
            "x\n\nWriter: codex\nChangelog: skip ( )",
            "malformed Changelog",
        ),
        (
            "x\n\nWriter: codex\nChangelog: skip ((nested))",
            "malformed Changelog",
        ),
        ("x\n\nWriter: codex\n\nbody", "missing Writer trailer"),
    ] {
        let output = git(dir.path(), &["commit", "--allow-empty", "-m", message]);
        assert!(!output.status.success(), "{message}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(diagnostic),
            "{output:?}"
        );
    }
    for message in [
        "x\n\nWriter: codex",
        "x\n\nHand-Edit: typo",
        "x\n\nWriter: codex\nChangelog: skip (test fixture)",
    ] {
        let output = git(dir.path(), &["commit", "--allow-empty", "-m", message]);
        assert!(output.status.success(), "{output:?}");
    }
}

#[test]
/// A managed launch supplies one canonical Writer trailer to real Git commits.
fn writer_provenance_commit_adds_run_owned_trailer() {
    let dir = repo();
    let run = pg_worker_core::run::record::new_run_id();
    let command = || {
        let mut command = fixture_git(dir.path());
        command
            .env("PG_WRITER_MODEL", "claude-sonnet-5-5")
            .env("PG_WRITER_RUN_ID", &run);
        command
    };
    let commit = |args: &[&str]| command().args(args).output().unwrap();
    let check_message = || {
        let output = git(dir.path(), &["log", "-1", "--format=%B"]);
        let message = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            message
                .lines()
                .filter(|line| line.starts_with("Writer:"))
                .count(),
            1
        );
        assert_eq!(
            message.trim_end().lines().last().unwrap(),
            format!("Writer: claude-sonnet-5-5 {run}")
        );
        message
    };
    for message in [
        "spec\n\nSpec-For: plangraph:EXAMPLE",
        "code\n\nPlan-Item: plangraph:EXAMPLE\nWriter: codex\nWriter: another",
        "fix: keep a conventional subject",
        "subject\n\n ------------------------ >8 ------------------------\nprose ------------------------ >8 ------------------------",
    ] {
        let output = commit(&["-c", "commit.cleanup=strip", "commit", "--allow-empty", "-m", message]);
        assert!(output.status.success(), "{output:?}");
        let committed = check_message();
        assert_eq!(committed.lines().next(), message.lines().next());
        for trailer in message
            .lines()
            .filter(|line| line.starts_with("Spec-For:") || line.starts_with("Plan-Item:"))
        {
            assert!(committed.lines().any(|line| line == trailer), "{committed}");
        }
        if message.starts_with("subject") {
            assert!(committed.contains(message));
        }
        if message.starts_with("fix:") {
            assert!(committed.contains("\n\nWriter: "));
        }
    }
    let amend = commit(&["commit", "--amend", "--no-edit", "--allow-empty"]);
    assert!(amend.status.success(), "{amend:?}");
    check_message();

    let root = dir.path();
    std::fs::write(
        root.join(".docs-map"),
        "# enforce-after: 2000-01-01\nfixture.rs -> docs/fixture.md\n",
    )
    .unwrap();
    assert!(git(root, &["add", ".docs-map"]).status.success());
    // Install the policy without staging the file whose change will require its mapping.
    let policy = commit(&["commit", "-m", "map fixture"]);
    assert!(policy.status.success(), "{policy:?}");
    std::fs::write(root.join("fixture.rs"), "fn main() {}\n").unwrap();
    assert!(git(root, &["add", "fixture.rs"]).status.success());
    let refused = commit(&["commit", "-m", "change mapped source"]);
    assert!(
        !refused.status.success()
            && String::from_utf8_lossy(&refused.stderr).contains("docs/fixture.md"),
        "{refused:?}"
    );
    assert!(git(root, &["rm", "--cached", "fixture.rs"])
        .status
        .success());
    for (key, value, expected) in [
        (
            "PG_WRITER_RUN_ID",
            Some("invalid"),
            "invalid managed writer run ID",
        ),
        (
            "PG_WRITER_RUN_ID",
            Some("run-short"),
            "invalid managed writer attribution",
        ),
        (
            "PG_WRITER_MODEL",
            Some("opus-fixture"),
            "invalid managed writer model",
        ),
        ("PG_WRITER_MODEL", None, "requires both model and run ID"),
        ("PG_WRITER_RUN_ID", None, "requires both model and run ID"),
    ] {
        let mut child = command();
        match value {
            Some(value) => child.env(key, value),
            None => child.env_remove(key),
        };
        let output = child
            .args(["commit", "--allow-empty", "-m", "invalid"])
            .output()
            .unwrap();
        assert!(
            !output.status.success() && String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
    }
    for message in ["# only a comment", "Writer: codex"] {
        let empty = commit(&[
            "-c",
            "commit.cleanup=strip",
            "commit",
            "--allow-empty",
            "-m",
            message,
        ]);
        assert!(
            !empty.status.success()
                && String::from_utf8_lossy(&empty.stderr).contains("requires a subject"),
            "{empty:?}"
        );
    }
    let editor = dir.path().join("editor");
    pg_worker_core::executable_test_support::write_ready_executable(
        &editor,
        br#"#!/bin/sh
cat > "$1" <<'EOF'
edited subject

# retained above Git's scissors

Plan-Item: plangraph:EXAMPLE
# ------------------------ >8 ------------------------
ignored tail
Writer: another
EOF
"#,
    );
    let edited = command()
        .env("GIT_EDITOR", editor)
        .args(["-c", "commit.cleanup=scissors", "commit", "--allow-empty"])
        .output()
        .unwrap();
    assert!(edited.status.success(), "{edited:?}");
    let message = check_message();
    assert!(message.contains("# retained above Git's scissors"));
    assert!(message.contains("Plan-Item: plangraph:EXAMPLE"));
    assert!(!message.contains("ignored tail"));
    let no_editor = commit(&[
        "-c",
        "commit.cleanup=scissors",
        "commit",
        "--allow-empty",
        "-m",
        "subject\n\n# retained without editor",
    ]);
    assert!(no_editor.status.success(), "{no_editor:?}");
    assert!(check_message().contains("# retained without editor"));
    assert!(git(dir.path(), &["branch", "other", "HEAD^"])
        .status
        .success());
    assert!(git(dir.path(), &["checkout", "other"]).status.success());
    assert!(git(
        dir.path(),
        &["commit", "--allow-empty", "-m", "other\n\nWriter: codex"]
    )
    .status
    .success());
    assert!(git(dir.path(), &["checkout", "main"]).status.success());
    let merged = commit(&["merge", "--no-ff", "other", "-m", "managed merge"]);
    assert!(merged.status.success(), "{merged:?}");
    check_message();
}

#[test]
/// An indistinguishable CLI scissors marker cannot conceal trailers or discard Writer.
fn managed_message_checks_both_possible_scissors_results() {
    let dir = repo();
    let root = dir.path();
    let run = pg_worker_core::run::record::new_run_id();
    let commit = |args: &[&str]| {
        fixture_git(root)
            .env("PG_WRITER_MODEL", "gpt-fixture")
            .env("PG_WRITER_RUN_ID", &run)
            .args(args)
            .output()
            .unwrap()
    };
    let with_banner = concat!(
        "subject\n\n# ------------------------ >8 ------------------------\n",
        "# Do not modify or remove the line above.\n",
        "# Everything below it will be ignored.\n\nWriter: ",
    );
    let without_banner = "subject\n\n# ------------------------ >8 ------------------------\n\nPlan-Item: plangraph:FIXTURE";
    for output in [
        commit(&["commit", "--allow-empty", "-m", with_banner]),
        commit(&["commit", "-v", "--allow-empty", "-m", without_banner]),
        commit(&[
            "-c",
            "commit.cleanup=scissors",
            "commit",
            "--allow-empty",
            "-m",
            "subject\n\n# ------------------------ >8 ------------------------\n# retained without editor",
        ]),
    ] {
        assert!(!output.status.success(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("ambiguous scissors") || stderr.contains("malformed Writer"),
            "{stderr}"
        );
    }
    let banner_only = concat!(
        "subject\n\n# ------------------------ >8 ------------------------\n",
        "# Vorlage nicht ändern.\n# Alles unterhalb wird ignoriert.",
    );
    let output = commit(&[
        "-c",
        "commit.cleanup=strip",
        "commit",
        "-v",
        "--allow-empty",
        "-m",
        banner_only,
    ]);
    assert!(output.status.success(), "{output:?}");
    let message = git(root, &["log", "-1", "--format=%B"]);
    assert_eq!(
        String::from_utf8_lossy(&message.stdout).trim_end(),
        format!("subject\n\nWriter: gpt-fixture {run}")
    );
}

#[cfg(target_os = "linux")]
#[test]
/// Git's staged verbose preview stays outside the final managed commit message.
fn managed_editor_preserves_trailers_above_verbose_diff() {
    let dir = repo();
    let root = dir.path();
    let run = pg_worker_core::run::record::new_run_id();
    let commit = |args: &[&str]| {
        fixture_git(root)
            .env("PG_WRITER_MODEL", "gpt-fixture")
            .env("PG_WRITER_RUN_ID", &run)
            .env("GIT_EDITOR", "true")
            .args(args)
            .output()
            .unwrap()
    };
    let message = "editor subject\n\nSpec-For: plangraph:FIXTURE";
    for (patch, args) in [
        ("first\n", vec!["commit", "-ev", "-m", message]),
        (
            "second\n",
            vec!["-c", "commit.verbose=true", "commit", "-e", "-m", message],
        ),
    ] {
        std::fs::write(root.join("staged.txt"), patch).unwrap();
        assert!(git(root, &["add", "staged.txt"]).status.success());
        let output = commit(&args);
        assert!(output.status.success(), "{output:?}");
        let committed = git(root, &["log", "-1", "--format=%B"]);
        assert_eq!(
            String::from_utf8_lossy(&committed.stdout).trim_end(),
            format!("{message}\nWriter: gpt-fixture {run}")
        );
    }
    let fake_preview = concat!(
        "subject\n\n# ------------------------ >8 ------------------------\n",
        "# example comment\n# example comment\n",
        "diff --git a/staged.txt b/staged.txt\n\nWriter: ",
    );
    let refused = commit(&[
        "-c",
        "commit.verbose=true",
        "commit",
        "--edit",
        "--no-verbose",
        "--allow-empty",
        "-m",
        "-v",
        "-m",
        fake_preview,
    ]);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("ambiguous scissors"),
        "{refused:?}"
    );
}

#[test]
fn actual_merge_commit_needs_no_trailers() {
    let dir = repo();
    for args in [
        vec!["commit", "--allow-empty", "-m", "base\n\nWriter: codex"],
        vec!["checkout", "-b", "other"],
        vec!["commit", "--allow-empty", "-m", "other\n\nWriter: codex"],
        vec!["checkout", "main"],
        vec!["merge", "--no-ff", "other", "-m", "merge without trailers"],
    ] {
        let output = git(dir.path(), &args);
        assert!(output.status.success(), "{output:?}");
    }
    assert_eq!(
        String::from_utf8_lossy(&git(dir.path(), &["rev-list", "--parents", "-1", "HEAD"]).stdout)
            .split_whitespace()
            .count(),
        3
    );
}

#[test]
fn missing_policy_fails_closed() {
    let dir = repo();
    std::fs::remove_file(dir.path().join("tools/ci_commit_gate.py")).unwrap();
    assert!(!git(
        dir.path(),
        &["commit", "--allow-empty", "-m", "x\n\nWriter: codex"]
    )
    .status
    .success());
}

#[test]
fn editor_comments_do_not_hide_valid_trailers() {
    let dir = repo();
    for (key, comment_char) in [
        ("core.commentChar", "#"),
        ("core.commentChar", ";"),
        ("core.commentChar", "auto"),
        ("core.commentString", "//"),
    ] {
        assert!(git(dir.path(), &["config", key, comment_char])
            .status
            .success());
        std::fs::write(dir.path().join("staged.txt"), comment_char).unwrap();
        assert!(git(dir.path(), &["add", "staged.txt"]).status.success());
        let output = pg_worker_core::git_test_support::command(dir.path())
            .args([
                "commit",
                "--allow-empty",
                "--edit",
                "--verbose",
                "-m",
                "editor commit\n\n# body forces auto to choose another prefix\n\nWriter: codex",
            ])
            .env("GIT_EDITOR", "true")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}

#[test]
fn installed_validator_works_in_an_older_linked_worktree() {
    let dir = repo();
    assert!(git(
        dir.path(),
        &["commit", "--allow-empty", "-m", "base\n\nWriter: codex"]
    )
    .status
    .success());
    let linked = tempfile::tempdir().unwrap();
    assert!(git(
        dir.path(),
        &[
            "worktree",
            "add",
            "--detach",
            linked.path().to_str().unwrap()
        ]
    )
    .status
    .success());
    // No gate script exists in this older worktree. The installed pair owns policy.
    assert!(!linked.path().join("tools/ci_commit_gate.py").exists());
    let output = git(
        linked.path(),
        &["commit", "--allow-empty", "-m", "x\n\nWriter: codex"],
    );
    assert!(output.status.success(), "{output:?}");
    let output = git(linked.path(), &["commit", "--allow-empty", "-m", "x"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing Writer trailer"));
}

#[test]
fn a_new_commit_after_a_merge_still_requires_attribution() {
    let dir = repo();
    for args in [
        vec!["commit", "--allow-empty", "-m", "base\n\nWriter: codex"],
        vec!["checkout", "-b", "other"],
        vec!["commit", "--allow-empty", "-m", "other\n\nWriter: codex"],
        vec!["checkout", "main"],
        vec!["merge", "--no-ff", "other", "-m", "merge without trailers"],
    ] {
        assert!(git(dir.path(), &args).status.success());
    }
    let output = git(
        dir.path(),
        &["commit", "--allow-empty", "-m", "merge without trailers"],
    );
    assert!(!output.status.success());
    let output = git(
        dir.path(),
        &["commit", "--allow-empty", "--amend", "--no-edit"],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing Writer trailer"));
}

#[test]
fn automatic_comments_without_scissors_match_the_final_message() {
    let dir = repo();
    assert!(git(dir.path(), &["config", "core.commentChar", "auto"])
        .status
        .success());
    for (message, valid) in [
        ("subject\n\n# body\n\nWriter: codex", true),
        (
            "subject\n\n# leading body\n\nWriter: codex\n\n# retained body",
            false,
        ),
    ] {
        let output = pg_worker_core::git_test_support::command(dir.path())
            .args(["commit", "--allow-empty", "--edit", "-m", message])
            .env("GIT_EDITOR", "true")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert_eq!(output.status.success(), valid, "{output:?}");
    }
}

#[test]
fn attribution_paragraphs_and_misplaced_known_trailers() {
    let dir = repo();
    let message = "fix typo\n\nExplain the correction.\n\nPlan-Item: plangraph:TEST\nHand-Edit: typo correction\nChangelog: skip (typo correction)\n\nCo-Authored-By: Claude <claude@example.invalid>\nClaude-Session: session_test";
    let output = git(dir.path(), &["commit", "--allow-empty", "-m", message]);
    assert!(output.status.success(), "{output:?}");
    for key in ["Plan-Item", "Writer", "Hand-Edit", "Changelog", "Gate-Edit"] {
        let value = match key {
            "Changelog" => "skip (typo correction)",
            "Gate-Edit" => "D-1234",
            _ => "codex",
        };
        for separator in ["\n", "\n\n"] {
            let message =
                format!("subject\n\n{key}: {value}{separator}Prose follows.\n\nWriter: codex");
            let output = git(dir.path(), &["commit", "--allow-empty", "-m", &message]);
            assert!(!output.status.success(), "{message}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(&format!("line 3: {key}")), "{stderr}");
            assert!(
                stderr.contains("outside trailing trailer block"),
                "{stderr}"
            );
        }
    }
}

/// A native writer's staged whitespace and item assignment are commit-time policy.
#[test]
fn writer_commits_refuse_staged_whitespace_and_unassigned_items() {
    let dir = repo();
    let root = dir.path();
    assert!(git(
        root,
        &["commit", "--allow-empty", "-m", "base\n\nWriter: codex"]
    )
    .status
    .success());
    let attempt = |item: &str| {
        pg_worker_core::git_test_support::command(root)
            .args([
                "commit",
                "-m",
                &format!("fixture\n\nPlan-Item: plangraph:{item}\nWriter: codex"),
            ])
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .env("PG_WRITER_PLAN_ITEMS", "[\"plangraph:ASSIGNED\"]")
            .output()
            .unwrap()
    };
    let path = root.join("note.txt");
    std::fs::write(&path, "line \n").unwrap();
    assert!(git(root, &["add", "note.txt"]).status.success());
    let whitespace = attempt("ASSIGNED");
    assert!(!whitespace.status.success(), "{whitespace:?}");
    assert!(String::from_utf8_lossy(&whitespace.stderr).contains("trailing whitespace"));
    std::fs::write(&path, "line\n").unwrap();
    assert!(git(root, &["add", "note.txt"]).status.success());
    let outside = attempt("OTHER");
    assert!(!outside.status.success(), "{outside:?}");
    assert!(String::from_utf8_lossy(&outside.stderr).contains("Plan-Item outside writer brief"));
    let accepted = attempt("ASSIGNED");
    assert!(accepted.status.success(), "{accepted:?}");
}

/// A rejected commit leaves its diagnostic, and a successful retry clears it.
#[test]
fn writer_hook_records_refusal_and_clears_it_on_success() {
    let dir = repo();
    let root = dir.path();
    assert!(git(
        root,
        &["commit", "--allow-empty", "-qm", "base\n\nWriter: codex"]
    )
    .status
    .success());
    let receipt = root.join("refusal.json");
    let attempt = |message: &str| {
        pg_worker_core::git_test_support::command(root)
            .args(["commit", "--allow-empty", "-m", message])
            .env("PG_WRITER_PLAN_ITEMS", "[\"plangraph:ASSIGNED\"]")
            .env(pg_worker_core::writer_publish::COMMIT_REFUSAL, &receipt)
            .output()
            .unwrap()
    };
    for (message, reason) in [
        ("fixture\n\nWriter: codex", "missing Plan-Item trailer"),
        (
            "fixture\n\nWriter: codex\nPlan-Item: plangraph:OTHER",
            "Plan-Item outside writer brief",
        ),
    ] {
        let out = attempt(message);
        assert!(!out.status.success(), "{out:?}");
        let text: String = serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
        assert!(text.contains(reason), "{text}");
    }
    let out = attempt("fixture\n\nWriter: codex\nPlan-Item: plangraph:ASSIGNED");
    assert!(out.status.success(), "{out:?}");
    assert!(!receipt.exists());
}

/// The writer's commit goes through the same range validators and staged formatter.
#[test]
fn writer_gate_refuses_removed_tests_missing_docs_private_words_and_unformatted_rust() {
    let dir = repo();
    let root = dir.path();
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools");
    std::fs::create_dir(root.join("tools/split")).unwrap();
    for file in [
        "check_changelog_docs.py",
        "preflight_private_scrub.py",
        "split/scrub_check.py",
        "split/make_public.py",
        "split/manifest.toml",
        "split/scrub_ci.toml",
    ] {
        std::fs::copy(tools.join(file), root.join("tools").join(file)).unwrap();
    }
    std::fs::create_dir(root.join("tests")).unwrap();
    std::fs::create_dir_all(root.join("rust/src")).unwrap();
    std::fs::write(
        root.join("rust/Cargo.toml"),
        "[package]\nname = 'fixture'\nversion = '0.1.0'\nedition = '2021'\n",
    )
    .unwrap();
    std::fs::write(
        root.join("rust/src/lib.rs"),
        "pub fn answer() -> i32 {\n    1\n}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("tests/test_fixture.py"),
        "def test_fixture():\n    assert True\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".docs-map"),
        "# enforce-after: 2026-01-01\nmapped.txt -> docs/fixture.md\n",
    )
    .unwrap();
    assert!(git(root, &["add", "."]).status.success());
    assert!(git(root, &["commit", "-m", "base\n\nWriter: codex"])
        .status
        .success());

    let words = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(words.path(), "fixture-private-sample\n").unwrap();
    let attempt = |message: &str| {
        let mut command = pg_worker_core::git_test_support::command(root);
        command
            .args(["commit", "-m", message])
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .env("PG_WRITER_PLAN_ITEMS", "[\"plangraph:ASSIGNED\"]")
            .env("PLANGRAPH_SCRUB_WORDS", words.path());
        pg_worker_core::host_command::capture(&mut command, std::time::Duration::from_secs(10))
            .unwrap()
    };
    let message = "fixture\n\nPlan-Item: plangraph:ASSIGNED\nWriter: codex\nChangelog: skip (isolated fixture)";
    let refusal = |out: Output, diagnostic: &str| {
        assert!(!out.status.success(), "{out:?}");
        let streams = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(streams.contains(diagnostic), "{streams}");
    };
    std::fs::write(root.join("misc.txt"), "fixture\n").unwrap();
    assert!(git(root, &["add", "misc.txt"]).status.success());
    refusal(
        attempt("fixture\n\nPlan-Item: plangraph:ASSIGNED\nWriter: "),
        "malformed Writer trailer",
    );
    refusal(
        attempt("fixture\n\nWriter: codex"),
        "missing Plan-Item trailer",
    );
    assert!(git(root, &["rm", "tests/test_fixture.py"]).status.success());
    refusal(
        attempt(message),
        "test removal without Test-Removal trailer",
    );
    assert!(git(
        root,
        &[
            "restore",
            "--source=HEAD",
            "--staged",
            "--worktree",
            "tests/test_fixture.py"
        ]
    )
    .status
    .success());
    std::fs::write(root.join("mapped.txt"), "fixture\n").unwrap();
    assert!(git(root, &["add", "mapped.txt"]).status.success());
    refusal(attempt(message), "docs/fixture.md");
    assert!(git(root, &["rm", "-f", "mapped.txt"]).status.success());
    std::fs::write(root.join("misc.txt"), "fixture-private-sample\n").unwrap();
    assert!(git(root, &["add", "misc.txt"]).status.success());
    refusal(attempt(message), "private-word");
    std::fs::write(root.join("misc.txt"), "fixture\n").unwrap();
    std::fs::write(root.join("rust/src/lib.rs"), "pub fn answer()->i32{2}\n").unwrap();
    assert!(git(root, &["add", "misc.txt", "rust/src/lib.rs"])
        .status
        .success());
    std::fs::write(
        root.join("rust/src/lib.rs"),
        "pub fn answer() -> i32 {\n    2\n}\n",
    )
    .unwrap();
    refusal(attempt(message), "cargo fmt --check failed");
}

#[path = "commit_message/writer_language.rs"]
mod writer_language;

/// Partial work must carry an assigned item, just like a completed item.
#[test]
fn writer_partial_trailer_requires_an_assigned_item() {
    let dir = repo();
    let root = dir.path();
    assert!(git(
        root,
        &["commit", "--allow-empty", "-qm", "base\n\nWriter: codex"]
    )
    .status
    .success());
    let receipt = root.join("refusal.json");
    let attempt = |trailer: &str| {
        pg_worker_core::git_test_support::command(root)
            .args([
                "-c",
                "trailer.separators==",
                "commit",
                "--allow-empty",
                "-m",
                &format!("fixture\n\nWriter: codex\n{trailer}"),
            ])
            .env("PG_WRITER_PLAN_ITEMS", "[\"plangraph:ASSIGNED\"]")
            .env(pg_worker_core::writer_publish::COMMIT_REFUSAL, &receipt)
            .output()
            .unwrap()
    };
    for (trailer, reason) in [
        ("", "missing Plan-Item trailer"),
        (
            "Plan-Item-Part: plangraph:OTHER",
            "Plan-Item outside writer brief",
        ),
    ] {
        let out = attempt(trailer);
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(reason),
            "{out:?}"
        );
        let text: String = serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
        assert!(text.contains(reason), "{text}");
    }
    let out = attempt("Plan-Item-Part: plangraph:ASSIGNED");
    assert!(out.status.success(), "{out:?}");
    assert!(!receipt.exists());
}
