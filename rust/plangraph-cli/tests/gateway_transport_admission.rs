#![cfg(unix)]

#[path = "../../test_support/python.rs"]
mod test_python;

use std::{env, fs, path::Path, process::Command};

/// Create history for a synthetic review repository with deterministic authorship.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Ordinary review asks the installed dispatcher to route and start its seat.
#[test]
fn ordinary_review_uses_the_installed_dispatcher_for_route_and_spawn() {
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("work");
    fs::create_dir(&work).unwrap();
    git(&work, &["init", "-b", "main"]);
    let tree = git(&work, &["write-tree"]);
    let base = git(&work, &["commit-tree", &tree, "-m", "base"]);
    fs::write(work.join("example.rs"), "pub fn example() {}\n").unwrap();
    git(&work, &["add", "example.rs"]);
    let tree = git(&work, &["write-tree"]);
    let head = git(
        &work,
        &[
            "commit-tree",
            &tree,
            "-p",
            &base,
            "-m",
            "feature\n\nWriter: gpt fixture",
        ],
    );
    git(&work, &["update-ref", "refs/heads/main", &head]);
    git(&work, &["update-ref", "refs/remotes/origin/main", &base]);
    let log = temp.path().join("calls");
    let python = temp.path().join("fixture-python");
    pg_worker_core::executable_test_support::write_executable(
        &python,
        "#!/bin/sh\nif [ \"$1:$2\" = '-m:plangraph.spawner.cli' ]; then exit 74; fi\nexec \"$PG_REVIEW_TEST_PYTHON\" \"$@\"\n",
    );
    pg_worker_core::executable_test_support::write_executable(
        temp.path().join("plangraph-spawn"),
        r#"#!/bin/sh
if [ "$1" = --state ]; then shift 2; fi
printf '%s\n' "$1" >> "$PG_REVIEW_DISPATCH_CALLS"
case "$1" in
  route)
    printf '%s\n' '{"first_leg":{"id":"go","family":"muse","harness":"opencode","tool_mode":"inline-only","max_request_tokens":200000},"legs":[{"id":"go","family":"muse","harness":"opencode","tool_mode":"inline-only","max_request_tokens":200000}]}'
    ;;
  spawn)
    printf '%s\n' '{"run_id":"run-preview","status":"dry_run","served_family":"muse","served_model":"opencode-go/muse-ember","chosen_leg":{"id":"go","family":"muse","harness":"opencode"}}'
    ;;
  *) exit 2 ;;
esac
"#,
    );
    let path = env::join_paths(
        std::iter::once(temp.path().to_owned())
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["review", "--repo"])
        .arg(&work)
        .args(["--base", &base, "--head", &head, "--no-fetch", "--dry-run"])
        .arg("--state")
        .arg(temp.path().join("state"))
        .env("PATH", path)
        .env_remove("PLANGRAPH_SPAWNER_CMD")
        .env("PG_REVIEW_DISPATCH_CALLS", &log)
        .env("PG_SPAWND_PYTHON", python)
        .env(
            "PG_REVIEW_TEST_PYTHON",
            test_python::command().get_program(),
        )
        .env(
            "PYTHONPATH",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src"),
        )
        .output()
        .unwrap();
    assert_eq!(
        fs::read_to_string(&log).unwrap_or_default(),
        "route\nspawn\n",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{output:?}");
}
