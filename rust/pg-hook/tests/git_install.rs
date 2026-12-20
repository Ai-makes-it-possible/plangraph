#![cfg(unix)]
#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

use std::path::Path;
use std::process::{Command, Output};

fn git(root: &Path, args: &[&str]) -> Output {
    pg_worker_core::git_test_support::command(root)
        .args(args)
        .env_remove("PG_WRITER_PLAN_ITEMS")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap()
}

/// A mapping in the worktree cannot satisfy docs-map coverage for staged source.
#[test]
fn commit_refuses_missing_staged_docs_mapping() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(git(root, &["init", "-b", "main"]).status.success());
    for directory in ["tools/hooks", "docs-map.d", "changelog.d", "rust", "docs"] {
        std::fs::create_dir_all(root.join(directory)).unwrap();
    }
    pg_worker_core::executable_test_support::write_executable(
        root.join("tools/ci_commit_gate.py"),
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ci_commit_gate.py"))
            .unwrap(),
    );
    std::fs::write(
        root.join("docs-map.d/policy"),
        "# enforce-after: 2000-01-01\n",
    )
    .unwrap();
    std::fs::write(root.join("docs-map.d/unmapped.json"), "[]\n").unwrap();
    assert!(git(root, &["add", "docs-map.d"]).status.success());
    let install = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
        .arg("--install")
        .arg(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");
    let base = git(root, &["commit", "-m", "base\n\nWriter: codex"]);
    assert!(base.status.success(), "{base:?}");
    let map = pg_worker_core::writer_docs_map::fragment_path("rust/example.rs");
    for (path, contents) in [
        ("rust/example.rs", "fn main() {}\n"),
        ("changelog.d/EXAMPLE.md", "- Add an example.\n"),
        ("docs/example.md", "# Example\n"),
        (&map, "rust/example.rs -> docs/example.md\n"),
    ] {
        std::fs::write(root.join(path), contents).unwrap();
    }
    assert!(git(root, &["add", "rust", "changelog.d"]).status.success());
    let commit = ["commit", "-m", "example\n\nWriter: codex"];
    let refused = git(root, &commit);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("unmapped source: rust/example.rs"),
        "{refused:?}"
    );
    assert!(git(root, &["add", &map, "docs"]).status.success());
    let accepted = git(root, &commit);
    assert!(accepted.status.success(), "{accepted:?}");
}

#[test]
fn installing_and_removing_a_lane_preserves_other_worktrees_hooks() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(git(root, &["init", "-b", "main"]).status.success());
    std::fs::create_dir_all(root.join("tools/hooks")).unwrap();
    std::fs::copy(
        source.join("tools/ci_commit_gate.py"),
        root.join("tools/ci_commit_gate.py"),
    )
    .unwrap();
    let pre_push = "tools/hooks/pre-push";
    pg_worker_core::executable_test_support::write_executable(
        root.join(pre_push),
        std::fs::read(source.join(pre_push)).unwrap(),
    );
    assert!(git(root, &["add", "."]).status.success());
    assert!(git(
        root,
        &["-c", "core.hooksPath=/dev/null", "commit", "-m", "fixture"]
    )
    .status
    .success());
    assert!(git(
        root,
        &["remote", "add", "origin", "https://example.invalid/public"]
    )
    .status
    .success());
    assert!(git(root, &["config", "core.hooksPath", "tools/hooks"])
        .status
        .success());
    let lane = tempfile::tempdir().unwrap();
    assert!(git(
        root,
        &["worktree", "add", "--detach", lane.path().to_str().unwrap()]
    )
    .status
    .success());
    // The legacy push installer must work before the Rust installer enables
    // worktreeConfig, even when a linked worktree already exists.
    assert_eq!(
        git(root, &["config", "--get", "extensions.worktreeConfig"])
            .status
            .code(),
        Some(1)
    );
    for checkout in [root, lane.path()] {
        let push_install = test_python::command()
            .arg(source.join("tools/check_push_gate.py"))
            .arg("--install")
            .arg(checkout)
            .env("PLANGRAPH_PUBLIC_REMOTES", "example.invalid")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(push_install.status.success(), "{push_install:?}");
    }
    assert_eq!(
        git(root, &["config", "--get", "extensions.worktreeConfig"])
            .status
            .code(),
        Some(1)
    );
    let install = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
        .arg("--install")
        .arg(lane.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");
    assert_eq!(
        String::from_utf8_lossy(
            &git(root, &["config", "--local", "--get", "core.hooksPath"]).stdout
        )
        .trim(),
        "tools/hooks"
    );
    let hooks = lane.path().join("tools/hooks");
    assert!(hooks.join("pre-commit").is_file());
    assert_eq!(
        String::from_utf8_lossy(&git(lane.path(), &["config", "--get", "core.hooksPath"]).stdout)
            .trim(),
        "tools/hooks"
    );
    assert!(git(
        lane.path(),
        &[
            "config",
            "--worktree",
            "core.hooksPath",
            hooks.to_str().unwrap()
        ]
    )
    .status
    .success());
    let push_install = test_python::command()
        .arg(source.join("tools/check_push_gate.py"))
        .arg("--install")
        .arg(lane.path())
        .env("PLANGRAPH_PUBLIC_REMOTES", "example.invalid")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(push_install.status.success(), "{push_install:?}");
    assert!(hooks.join("commit-msg").is_file());
    let rejected = git(lane.path(), &["commit", "--allow-empty", "-m", "x"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("missing Writer trailer"));
    assert!(git(
        root,
        &[
            "worktree",
            "remove",
            "--force",
            lane.path().to_str().unwrap()
        ]
    )
    .status
    .success());
    assert_eq!(
        String::from_utf8_lossy(&git(root, &["config", "--get", "core.hooksPath"]).stdout).trim(),
        "tools/hooks"
    );
    assert!(root.join("tools/hooks/pre-push").is_file());
    assert!(!root.join("tools/hooks/pre-commit").exists());
    let gate_path = root.join("tools/ci_commit_gate.py");
    let modern_gate = std::fs::read_to_string(&gate_path).unwrap();
    let legacy_gate = modern_gate.replace("add_parser('commit-message')", "add_parser('legacy')");
    assert_ne!(modern_gate, legacy_gate);
    std::fs::write(&gate_path, legacy_gate).unwrap();
    assert!(git(root, &["add", "tools/ci_commit_gate.py"])
        .status
        .success());
    assert!(git(root, &["commit", "-m", "legacy validator"])
        .status
        .success());
    std::fs::write(&gate_path, modern_gate).unwrap();
    assert!(git(root, &["add", "tools/ci_commit_gate.py"])
        .status
        .success());
    assert!(git(root, &["commit", "-m", "modern validator"])
        .status
        .success());
    let installed = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
        .arg("--install")
        .arg(root)
        .output()
        .unwrap();
    assert!(installed.status.success(), "{installed:?}");
    assert!(git(root, &["checkout", "--detach", "HEAD~1"])
        .status
        .success());
    let valid = git(
        root,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "older branch\n\nWriter: codex",
        ],
    );
    assert!(valid.status.success(), "{valid:?}");
    let invalid = git(root, &["commit", "--allow-empty", "-m", "x"]);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("missing Writer trailer"));
}

/// Reinstall a managed pre-commit even after commit-msg has moved to another build.
#[test]
fn reinstall_refreshes_a_stale_pre_commit_and_preserves_a_custom_hook() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    assert!(git(root, &["init", "-b", "main"]).status.success());
    let hooks = root.join("tools/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::copy(
        source.join("tools/ci_commit_gate.py"),
        root.join("tools/ci_commit_gate.py"),
    )
    .unwrap();
    let install = || {
        let output = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
            .args(["--install", root.to_str().unwrap()])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    install();
    let pre_commit = hooks.join("pre-commit");
    let current = std::fs::read(hooks.join("commit-msg")).unwrap();
    let mut stale = current.clone();
    stale.extend_from_slice(b"previous build");
    pg_worker_core::executable_test_support::write_executable(&pre_commit, stale);
    install();
    assert!(std::fs::read(&pre_commit).unwrap() == current);

    let legacy = b"\0PG_WRITER_PLAN_ITEMS\0cannot configure worktree Git hooks";
    for name in ["commit-msg", "pre-commit"] {
        pg_worker_core::executable_test_support::write_executable(hooks.join(name), legacy);
    }
    install();
    assert!(std::fs::read(&pre_commit).unwrap() == current);

    pg_worker_core::executable_test_support::write_executable(&pre_commit, legacy);
    assert_ne!(std::fs::read(hooks.join("commit-msg")).unwrap(), legacy);
    install();
    assert!(std::fs::read(&pre_commit).unwrap() == current);

    let custom = b"#!/bin/sh\nexit 0\n";
    pg_worker_core::executable_test_support::write_executable(&pre_commit, custom);
    install();
    assert_eq!(std::fs::read(&pre_commit).unwrap(), custom);
}

/// Catch a staged private word through the installed hook and the CI tree scanner.
#[test]
fn installed_public_scrub_and_ci_refuse_private_words_without_echoing_them() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(git(root, &["init", "-b", "main"]).status.success());
    std::fs::create_dir_all(root.join("tools/hooks")).unwrap();
    std::fs::create_dir(root.join("tools/split")).unwrap();
    for file in [
        "ci_commit_gate.py",
        "preflight_private_scrub.py",
        "split/make_public.py",
        "split/scrub_check.py",
        "split/manifest.toml",
        "split/scrub_ci.toml",
    ] {
        let contents = std::fs::read(source.join(file)).unwrap();
        std::fs::write(root.join("tools").join(file), contents).unwrap();
    }
    assert!(git(root, &["commit", "--allow-empty", "-m", "fixture"])
        .status
        .success());
    let install = Command::new(env!("CARGO_BIN_EXE_commit-msg"))
        .args(["--install", root.to_str().unwrap()])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");

    let word = "fixture-violet-parade";
    let config = tempfile::tempdir().unwrap();
    let words = config.path().join("plangraph/scrub-words.txt");
    std::fs::create_dir(words.parent().unwrap()).unwrap();
    std::fs::write(&words, word).unwrap();
    let file = root.join("fixture.txt");
    std::fs::write(&file, word).unwrap();
    assert!(git(root, &["add", "fixture.txt"]).status.success());

    // The worktree was cleaned after staging. Git must still refuse the index.
    std::fs::write(&file, "clean\n").unwrap();
    let hook = pg_worker_core::git_test_support::command(root)
        .args(["commit", "-m", "fixture\n\nWriter: codex"])
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env_remove("PG_WRITER_PLAN_ITEMS")
        .env_remove("PLANGRAPH_SCRUB_WORDS")
        .env("XDG_CONFIG_HOME", config.path())
        .output()
        .unwrap();
    let refuse = |output: Output| {
        assert!(!output.status.success());
        let streams = [output.stdout, output.stderr].concat();
        let diagnostic = String::from_utf8_lossy(&streams);
        assert!(!diagnostic.contains(word));
        assert!(
            diagnostic.contains("fixture.txt:1: private-word"),
            "{diagnostic}"
        );
    };
    refuse(hook);

    let scan = || {
        test_python::command()
            .current_dir(root)
            .args([
                "tools/split/scrub_check.py",
                ".",
                "--rules",
                "tools/split/manifest.toml",
                "--rules",
                "tools/split/scrub_ci.toml",
                "--words",
            ])
            .arg(&words)
            .output()
            .unwrap()
    };
    assert!(scan().status.success());
    std::fs::write(&file, word).unwrap();
    refuse(scan());
    std::fs::remove_file(&words).unwrap();
    assert_eq!(scan().status.code(), Some(2));
}
