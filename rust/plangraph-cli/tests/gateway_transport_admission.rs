#![cfg(unix)]

#[path = "gateway_transport_admission/keeper.rs"]
mod keeper;
#[path = "gateway_transport_admission/seats.rs"]
mod seats;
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
    ordinary_review_dispatch("opencode-go/muse-ember", true);
}

/// A retired route cannot hand the review brief to spawn, even with a direct credential.
#[test]
fn ordinary_review_stops_before_spawn_when_the_installed_route_is_retired() {
    ordinary_review_dispatch("meta/muse-ember-1.1", false);
}

fn ordinary_review_dispatch(model: &str, allow: bool) {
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
    let dispatcher = test_python::spawnd_binary();
    let interpreter = test_python::command().get_program().to_owned();
    let adapter = temp.path().join("route-adapter");
    fs::create_dir(temp.path().join("bin")).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        temp.path().join("bin/plangraph-spawn"),
        "#!/bin/sh\nexec \"$PG_REVIEW_TEST_SPAWND\" \"$@\"\n",
    );
    pg_worker_core::executable_test_support::write_executable(
        &adapter,
        r#"#!/bin/sh
if [ "$1" = --state ]; then shift 2; fi
printf '%s\n' "$1" >> "$PG_REVIEW_DISPATCH_CALLS"
case "$1" in
  route)
    leg=$(printf '{"id":"fixture","model":"%s","family":"muse","harness":"opencode","tool_mode":"inline-only","max_request_tokens":200000}' "$PG_REVIEW_DISPATCH_MODEL")
    printf '{"first_leg":%s,"legs":[%s]}\n' "$leg" "$leg"
    ;;
  spawn)
    printf '%s\n' '{"run_id":"run-preview","status":"dry_run","served_family":"muse","served_model":"opencode-go/muse-ember","chosen_leg":{"id":"go","family":"muse","harness":"opencode"}}'
    ;;
  *) exit 2 ;;
esac
"#,
    );
    let path = env::join_paths(
        std::iter::once(Path::new("bin").to_owned())
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(temp.path())
        .args(["review", "--repo"])
        .arg(&work)
        .args(["--base", &base, "--head", &head, "--no-fetch", "--dry-run"])
        .arg("--state")
        .arg(temp.path().join("state"))
        .env("PATH", path)
        .env_remove("PLANGRAPH_SPAWNER_CMD")
        .env("PG_REVIEW_DISPATCH_CALLS", &log)
        .env("PG_REVIEW_TEST_SPAWND", dispatcher)
        .env("PG_REVIEW_DISPATCH_MODEL", model)
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .env("PG_SPAWND_ADAPTER", adapter)
        .env("META_API_KEY", "fixture")
        .env("PG_SPAWND_PYTHON", python)
        .env("PG_REVIEW_TEST_PYTHON", interpreter)
        .env(
            "PYTHONPATH",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src"),
        )
        .output()
        .unwrap();
    assert_eq!(
        fs::read_to_string(&log).unwrap_or_default(),
        if allow { "route\nspawn\n" } else { "route\n" },
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.success(), allow, "{output:?}");
    if !allow {
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("direct Meta API transport is permanently disabled"),
            "{output:?}"
        );
    }
}
