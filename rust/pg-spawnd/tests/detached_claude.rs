#![cfg(unix)]

#[path = "common/spawnd_env.rs"]
mod spawnd_env;
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "../../test_support/build_host.rs"]
mod build_host;

const REVIEW_ARGS: &str = "PG_DETACHED_CLAUDE_REVIEW_ARGS";

/// Enter the production review command in a process with isolated fixture settings.
#[test]
fn review_command_fixture() {
    if let Ok(args) = std::env::var(REVIEW_ARGS) {
        let args: Vec<String> = serde_json::from_str(&args).unwrap();
        std::process::exit(plangraph_cli::review::run(&args));
    }
}

/// Run Git against the isolated fixture repository.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Exercise the real CLI, Unix supervisor, and record writer with a local Claude fixture.
#[test]
fn detached_head_review_launches_claude_without_a_stamp_or_shell_tools() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    let commit = |message| {
        git(
            &repo,
            &[
                "-c",
                "user.name=Review Fixture",
                "-c",
                "user.email=fixture@example.com",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "-m",
                message,
            ],
        );
    };
    fs::write(repo.join("fixture-seed.txt"), "seed\n").unwrap();
    git(&repo, &["add", "fixture-seed.txt"]);
    commit("base");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    fs::write(repo.join("reviewed.rs"), "pub fn changed() {}\n").unwrap();
    git(&repo, &["add", "reviewed.rs"]);
    commit("feature\n\nWriter: gpt run-review");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["checkout", "--detach", &base]);
    fs::write(repo.join("fixture-seed.txt"), "dirty caller\n").unwrap();

    let runtime = tmp.path().join("runtime");
    let socket = runtime.join("plangraph/spawnd.sock");
    fs::create_dir_all(socket.parent().unwrap()).unwrap();
    for dir in [&runtime, socket.parent().unwrap()] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let state = tmp.path().join("state");
    let policy = tmp.path().join("policy.json");
    fs::write(&policy, json!({"paused_harnesses":{
        "agy":{"allowed_roles":[]},"opencode":{"allowed_roles":[]},"codex":{"allowed_roles":[]},
        "qodercli":{"allowed_roles":[]},"openrouter":{"allowed_roles":[]},"omniroute":{"allowed_roles":[]}
    }}).to_string()).unwrap();
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let trace = tmp.path().join("claude-cwd");
    let binary = spawnd_env::spawnd_binary();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    std::os::unix::fs::symlink(binary, bin.join("pg-spawnd")).unwrap();
    let answer = format!("FILES READ: reviewed.rs\nHEAD: {head}\nTEST-GAMING: no\nVERDICT: PASS\n");
    let init = json!({"type":"system","subtype":"init","model":"claude-sonnet-5-6"});
    let result = json!({"type":"result","is_error":false,"result":answer});
    pg_worker_core::executable_test_support::write_executable(
        bin.join("claude"),
        format!(
            r#"#!/bin/sh
set -eu
case "${{1:-}}" in --version) echo 'Claude Code fixture'; exit 0;; esac
test "$(git rev-parse HEAD)" = '{head}'
test "$(git rev-parse --abbrev-ref HEAD)" = HEAD
test -f reviewed.rs
case " $* " in *' --model claude-sonnet-5-6 '* ) ;; *) exit 21;; esac
case " $* " in *' --effort high '* ) ;; *) exit 22;; esac
case " $* " in *' --tools Read,Grep,Glob '* ) ;; *) exit 23;; esac
printf '%s\n' "$PWD" > '{trace}'
cat >/dev/null
printf '%s\n' '{init}' '{result}'
"#,
            trace = trace.display()
        ),
    );
    let path = std::env::join_paths(
        std::iter::once(bin.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let configure = |cmd: &mut Command| {
        build_host::configure(
            cmd,
            &tmp.path().join("host"),
            "fixture-review",
            Some(&tmp.path().join("build-mount")),
        );
        cmd.env("PATH", &path)
            .env("HOME", tmp.path())
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("XDG_STATE_HOME", tmp.path().join("xdg-state"))
            .env("PYTHONPATH", &source)
            .env("PG_SPAWND_PYTHON", test_python::command().get_program())
            .env("PLANGRAPH_ROUTE_POLICY", &policy)
            .env("PLANGRAPH_OMNIROUTE_LEG_STATE", "0")
            .env("PLANGRAPH_OWN_HARNESS", "off")
            .env("PLANGRAPH_CATALOG_DB", tmp.path().join("catalog.sqlite"))
            .env_remove("PLANGRAPH_HOST")
            .env_remove("PLANGRAPH_PLACED_HOST")
            .env_remove("PLANGRAPH_PLACEMENT")
            .env_remove("PG_SPAWND_ADAPTER")
            .env_remove("PG_SPAWND_LAUNCH_CMD")
            .env_remove("PLANGRAPH_BIN")
            .env_remove("PLANGRAPH_SPAWNER_CMD")
            .env_remove("PG_SPAWND_INSTALLED_LAUNCHER");
    };
    struct Daemon(std::process::Child);
    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut daemon = Command::new(bin.join("pg-spawnd"));
    configure(&mut daemon);
    let mut daemon = Daemon(
        daemon
            .args(["serve", "--no-scope", "--socket"])
            .arg(&socket)
            .arg("--state")
            .arg(&state)
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !socket.exists() {
        assert!(daemon.0.try_wait().unwrap().is_none() && Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }

    let mut command = Command::new(std::env::current_exe().unwrap());
    configure(&mut command);
    let output = command
        .args(["--exact", "review_command_fixture", "--nocapture"])
        .env(
            REVIEW_ARGS,
            json!(["--repo", repo, "--head", head, "--seats", "--wait", "20", "--state", state])
                .to_string(),
        )
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_ne!(
        fs::read_to_string(&trace).unwrap().trim(),
        repo.to_str().unwrap()
    );
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), base);
    assert_eq!(
        fs::read_to_string(repo.join("fixture-seed.txt")).unwrap(),
        "dirty caller\n"
    );
    let records: Vec<Value> = fs::read_dir(state.join("runs"))
        .unwrap()
        .flatten()
        .filter_map(|entry| fs::read(entry.path().join("record.json")).ok())
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        .collect();
    let seat = records
        .iter()
        .find(|row| row["head_sha"] == head && row["verdict"] == "pass")
        .unwrap_or_else(|| panic!("missing witnessed seat: {records:?}"));
    assert_eq!(seat["cwd"], fs::read_to_string(trace).unwrap().trim());
    assert_eq!(seat["chosen_leg"]["harness"], "claude");
    assert_eq!(seat["chosen_leg"]["effort"], "high");
    assert_eq!(seat["served_model"], "claude-sonnet-5-6");
    assert_eq!(seat["completion"]["head_sha"], head);
    let evidence = PathBuf::from(seat["seat_dir"].as_str().unwrap()).join("evidence.json");
    let evidence: Value = serde_json::from_slice(&fs::read(evidence).unwrap()).unwrap();
    assert_eq!(evidence["verdict"], "pass");
    assert_eq!(evidence["tested"], false);
}
