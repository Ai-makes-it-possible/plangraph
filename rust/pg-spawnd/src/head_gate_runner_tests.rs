use super::*;
use pg_worker_core::executable_test_support::write_ready_executable;
use std::fs;

struct Held(PathBuf);

impl Drop for Held {
    /// Publish the lease's lifetime to the fixture's actual subprocesses.
    fn drop(&mut self) {
        fs::write(&self.0, []).unwrap();
    }
}

/// Per-turn execution shares one staged binary across docs and language gates.
#[test]
fn writer_provenance_head_gate_preserves_shared_check_receipts() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let repo = root.join("repo");
    fs::create_dir_all(repo.join("tools")).unwrap();
    fs::create_dir_all(repo.join("rust/pg-policy")).unwrap();
    fs::write(repo.join("rust/pg-policy/Cargo.toml"), []).unwrap();
    for name in [
        "check_file_size",
        "check_changelog_docs",
        "ci_commit_gate",
        "preflight_private_scrub",
        "check_new_code_lang",
    ] {
        fs::write(repo.join(format!("tools/{name}.py")), []).unwrap();
    }
    for args in [
        vec!["init", "-q"],
        vec!["add", "."],
        vec!["commit", "-qm", "base"],
    ] {
        assert!(pg_worker_core::git_test_support::command(&repo)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let base = git(&repo, &["rev-parse", "HEAD"]).unwrap();
    let head = &base;
    let binary = root.join("fixture-policy");
    write_ready_executable(&binary, b"#!/bin/sh\nexit 0\n");
    let cargo = root.join("cargo-fixture");
    let artifact = serde_json::json!({
        "reason":"compiler-artifact","target":{"name":"pg-policy","kind":["bin"]},
        "executable":binary,
    });
    write_ready_executable(
        &cargo,
        format!(
            "#!/bin/sh\nset -eu\n[ \"$FIXTURE_LEASE\" = \"$FIXTURE/lease\" ]\nprintf 'build\\n' >> \"$FIXTURE/builds\"\nprintf '%s\\n' '{artifact}'\n"
        )
        .as_bytes(),
    );
    let runner = root.join("gate-fixture");
    write_ready_executable(
        &runner,
        br#"#!/bin/sh
set -eu
basename "$1" >> "$FIXTURE/order"
case "$1" in
    */check_changelog_docs.py|*/check_new_code_lang.py)
        [ -x "$PG_POLICY_BIN" ]
        [ "$FIXTURE_LEASE" = "$FIXTURE/lease" ]
        printf '%s\n' "$PG_POLICY_BIN" >> "$FIXTURE/policy-paths" ;;
esac
if [ "${1##*/}" != check_file_size.py ]; then
    [ ! -e "$FIXTURE/dropped" ]
fi
if [ "$FAIL_TRAILERS" = true ] && [ "${1##*/}" = ci_commit_gate.py ]; then
    exit 17
fi
"#,
    );
    for (with_words, fail) in [(false, false), (true, false), (true, true)] {
        for name in ["dropped", "builds", "policy-paths", "order"] {
            let _ = fs::remove_file(root.join(name));
        }
        let result = run_with(
            &Gate {
                cwd: &repo,
                base: &base,
                head,
                keys: &[],
                words: with_words.then_some(root),
            },
            |program| {
                if program == "git" {
                    return pg_worker_core::git_test_support::command(&repo);
                }
                let mut command = Command::new(if program == "cargo" { &cargo } else { &runner });
                command
                    .env("FIXTURE", root)
                    .env("FAIL_TRAILERS", fail.to_string());
                command
            },
            |child| {
                child.env("FIXTURE_LEASE", root.join("lease"));
                Ok(Some(Box::new(Held(root.join("dropped")))))
            },
        );
        assert!(root.join("dropped").is_file());
        assert_eq!(fs::read_to_string(root.join("builds")).unwrap(), "build\n");
        let mut executed = vec![
            "check_file_size.py",
            "check_changelog_docs.py",
            "ci_commit_gate.py",
        ];
        if !fail {
            if with_words {
                executed.push("preflight_private_scrub.py");
            }
            executed.push("check_new_code_lang.py");
        }
        let order = fs::read_to_string(root.join("order")).unwrap();
        assert_eq!(order.lines().collect::<Vec<_>>(), executed);
        if fail {
            assert!(result.unwrap_err().contains("ci_commit_gate.py"));
            continue;
        }
        let (_, checks) = result.unwrap();
        let ids = checks
            .iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>();
        let mut expected = vec!["check-file-size", "check-changelog-docs", "ci-commit-gate"];
        if with_words {
            expected.push("preflight-private-scrub");
        }
        expected.push("check-new-code-lang");
        assert_eq!(ids, expected);
        let paths = fs::read_to_string(root.join("policy-paths")).unwrap();
        let paths = paths.lines().collect::<Vec<_>>();
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], paths[1]);
        assert!(!Path::new(paths[0]).exists());
    }
}

/// A head that tracks the done-gate entry is checked by it, and cannot shed it.
#[test]
fn writer_gates_entry_runs_on_a_head_that_tracks_it() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let repo = root.join("repo");
    let entry = repo.join("rust/plangraph-cli/src/writer_gates.rs");
    fs::create_dir_all(entry.parent().unwrap()).unwrap();
    fs::write(&entry, []).unwrap();
    let fixture_git = |args: &[&str]| {
        assert!(pg_worker_core::git_test_support::command(&repo)
            .args(args)
            .status()
            .unwrap()
            .success());
    };
    for args in [
        &["init", "-q"][..],
        &["add", "."],
        &["commit", "-qm", "base"],
    ] {
        fixture_git(args);
    }
    let base = git(&repo, &["rev-parse", "HEAD"]).unwrap();
    let cli = root.join("plangraph-fixture");
    write_ready_executable(
        &cli,
        br#"#!/bin/sh
[ "$1 $2 $3 $5 $#" = "ci writer-gates --base --head 6" ] || { echo "unknown argument: $*"; exit 2; }
echo "$PLANGRAPH_WRITER_GATES_REMOTE $*" >> "$FIXTURE/calls"
[ "$FAIL" = false ] || { echo 'writer gate clippy: rust/x.rs:1'; exit 1; }
"#,
    );
    let check = |head: &str, fail: bool| {
        run_with(
            &Gate {
                cwd: &repo,
                base: &base,
                head,
                keys: &[],
                words: None,
            },
            |program| {
                if program == "git" {
                    return pg_worker_core::git_test_support::command(&repo);
                }
                assert_eq!(program, "plangraph");
                let mut command = Command::new(&cli);
                command.env("FIXTURE", root).env("FAIL", fail.to_string());
                command
            },
            |_| Ok(None),
        )
    };
    let (_, checks) = check(&base, false).unwrap();
    assert_eq!(checks[0].label, "writer-gates");
    assert_eq!(
        fs::read_to_string(root.join("calls")).unwrap(),
        format!("origin ci writer-gates --base {base} --head {base}\n")
    );
    let refusal = check(&base, true).unwrap_err();
    assert!(refusal.contains("rust/x.rs:1"), "{refusal}");
    fs::remove_file(&entry).unwrap();
    fixture_git(&["commit", "-qam", "drop the gates"]);
    let head = git(&repo, &["rev-parse", "HEAD"]).unwrap();
    let refusal = check(&head, false).unwrap_err();
    assert!(
        refusal.contains("writer_gates.rs: required gate"),
        "{refusal}"
    );
}
