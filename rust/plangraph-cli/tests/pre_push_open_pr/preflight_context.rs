//! Exercise the production hook's preflight worktree and trusted policy environment.

use super::super::{diagnostics, git};
use super::{run_hook_with_remote, test_python, Fixture, Path};

/// Preserve the pushed worktree, trusted size policy and preflight flags through train delegation.
#[test]
fn test_hook_preflight_keeps_policy_context() {
    let f = Fixture::new();
    let repo = f.dir.path();
    git(repo, &["checkout", "--detach", &f.base]);
    let tools = repo.join("tools");
    std::fs::create_dir(&tools).unwrap();
    std::fs::write(tools.join("preflight.py"), "").unwrap();
    std::fs::write(tools.join("check_file_size.py"), "LIMIT = 1000\n").unwrap();
    std::fs::write(tools.join("check_new_code_lang.py"), "# fixture\n").unwrap();
    std::fs::write(tools.join("ast.py"), "# checkout-only fixture\n").unwrap();
    git(repo, &["add", "tools"]);
    git(
        repo,
        &[
            "commit",
            "-qm",
            "Fixture preflight\n\nGate-Edit: D-7247\nWriter: codex/gpt-test",
        ],
    );
    let part = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "--detach", &f.base]);
    git(
        repo,
        &["merge", "--no-ff", "-m", "Join fixture part", &part],
    );
    let head = git(repo, &["rev-parse", "HEAD"]);
    let manifest = repo.join("train.heads");
    std::fs::write(&manifest, format!("{part}\n")).unwrap();
    git(repo, &["update-ref", "refs/remotes/origin/part", &part]);
    let interpreter = test_python::command().get_program().to_owned();
    let wrapper = repo.join("bin/preflight-interpreter");
    pg_worker_core::executable_test_support::write_executable(
        &wrapper,
        r##"#!/bin/sh
case "$1" in
  */tools/preflight.py)
    test -z "${GIT_DIR+x}" && test -z "${GIT_INDEX_FILE+x}" || exit 31
    test "$PREFLIGHT_PYTHON" = "$0" || exit 32
    test "$PWD/tools/preflight.py" = "$1" || exit 33
    test -L "$PREFLIGHT_TOOLS_DIR/check_file_size.py" || exit 34
    test "$PREFLIGHT_TOOLS_DIR/check_file_size.py" -ef "$FIXTURE_CHECKER" || exit 35
    test "$(cat "$PWD/tools/check_file_size.py")" = "LIMIT = 1000" || exit 36
    test "$(cat "$PREFLIGHT_TOOLS_DIR/check_new_code_lang.py")" = "# fixture" || exit 37
    "$FIXTURE_PYTHON" "$PREFLIGHT_TOOLS_DIR/check_file_size.py" --help > "$FIXTURE_LOG.help" || exit 38
    printf '%s\n' "$PWD" "$PREFLIGHT_TOOLS_DIR" "$PREFLIGHT_FAST" "$@" > "$FIXTURE_LOG"
    exit "$FIXTURE_RESULT";;
esac
exec "$FIXTURE_PYTHON" "$@"
"##,
    );
    let log = repo.join("preflight.log");
    let checker = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/check_file_size.py")
        .canonicalize()
        .unwrap();
    let git_dir = repo.join(".git");
    let index = git_dir.join("index");
    for (branch, fast, expected_fast) in [
        ("topic", "1", false),
        ("phase/affected", "1", false),
        ("land/another-branch", "1", false),
        ("batch/example", "1", false),
        ("train/example", "1", true),
        ("land/train-example", "1", true),
        ("land/train-example", "0", false),
    ] {
        for expected in ["0", "1"] {
            let output = run_hook_with_remote(
                &f,
                &format!("refs/heads/{branch}"),
                &head,
                &"0".repeat(40),
                &[
                    ("FIXTURE_PYTHON", interpreter.to_str().unwrap()),
                    ("FIXTURE_LOG", log.to_str().unwrap()),
                    ("FIXTURE_CHECKER", checker.to_str().unwrap()),
                    ("FIXTURE_RESULT", expected),
                    ("PREFLIGHT_PYTHON", wrapper.to_str().unwrap()),
                    ("PREFLIGHT_FAST", fast),
                    ("PLANGRAPH_TRAIN_MANIFEST", manifest.to_str().unwrap()),
                    ("GIT_DIR", git_dir.to_str().unwrap()),
                    ("GIT_INDEX_FILE", index.to_str().unwrap()),
                ],
            );
            let report = diagnostics(&output);
            assert_eq!(
                output.status.code(),
                Some(expected.parse().unwrap()),
                "{branch}: {report}"
            );
            assert_eq!(
                report.contains("manifest ok"),
                branch == "land/train-example",
                "{report}"
            );
            let got = std::fs::read_to_string(&log).unwrap();
            std::fs::remove_file(&log).unwrap();
            let lines: Vec<_> = got.lines().collect();
            let (worktree, policy) = (Path::new(lines[0]), Path::new(lines[1]));
            assert_ne!(worktree, repo);
            assert_eq!(Path::new(lines[3]), worktree.join("tools/preflight.py"));
            assert!(!worktree.exists() && !policy.exists());
            assert_eq!(lines[2], fast);
            let value = |flag| lines.windows(2).find(|pair| pair[0] == flag).unwrap()[1];
            assert_eq!(value("--base"), part);
            assert_eq!(value("--scrub-base"), f.base);
            assert_eq!(value("--head"), head);
            assert_eq!(lines.contains(&"--fast"), expected_fast);
            assert_eq!(lines.contains(&"--lane"), !branch.starts_with("phase/"));
            let help = std::fs::read_to_string(log.with_extension("log.help")).unwrap();
            assert!(help.contains("usage: check-file-size"));
        }
    }
}

/// The hook hands the pushed head to the one done-gate entry and refuses what it refuses.
#[test]
fn test_hook_runs_the_writer_done_gates_on_the_pushed_head() {
    let f = Fixture::new();
    let repo = f.dir.path();
    git(repo, &["checkout", "--detach", &f.base]);
    for path in [
        "tools/preflight.py",
        "rust/plangraph-cli/src/writer_gates.rs",
    ] {
        std::fs::create_dir_all(repo.join(path).parent().unwrap()).unwrap();
        std::fs::write(repo.join(path), "").unwrap();
    }
    git(repo, &["add", "tools", "rust"]);
    git(
        repo,
        &[
            "commit",
            "-qm",
            "Fixture gates\n\nGate-Edit: D-7247\nWriter: codex/gpt-test",
        ],
    );
    let head = git(repo, &["rev-parse", "HEAD"]);
    let cli = repo.join("bin/plangraph");
    std::fs::remove_file(&cli).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        &cli,
        format!(
            "#!/bin/sh\nif [ \"$1 $2\" = 'ci writer-gates' ]; then echo \"$*\" > \"$FIXTURE_LOG\"; exit \"$FIXTURE_GATES\"; fi\nexec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_plangraph")
        ),
    );
    let log = repo.join("gates.log");
    for (code, expected) in [("0", 0), ("9", 1)] {
        let output = run_hook_with_remote(
            &f,
            "refs/heads/topic",
            &head,
            &"0".repeat(40),
            &[
                ("FIXTURE_LOG", log.to_str().unwrap()),
                ("FIXTURE_GATES", code),
            ],
        );
        assert_eq!(
            output.status.code(),
            Some(expected),
            "{}",
            diagnostics(&output)
        );
        let call = std::fs::read_to_string(&log).unwrap();
        assert!(call.starts_with("ci writer-gates --worktree "), "{call}");
        assert!(
            call.ends_with(&format!(" --base {} --head {head}\n", f.base)),
            "{call}"
        );
    }
}
