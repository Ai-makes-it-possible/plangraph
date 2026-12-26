//! The receiving review spawn starts a real reviewer process in a detached, remote-free checkout
//! of exactly the requested head. The reviewer itself reports what it sees.
#![cfg(unix)]

#[path = "common/binary.rs"]
mod binary;
mod common;
#[allow(dead_code)]
#[path = "common/placement.rs"]
mod placement;
#[path = "../../test_support/review_registry.rs"]
mod review_registry;
#[path = "../../test_support/python.rs"]
mod test_python;

use common::{ChildGuard, McpClient, TempDir};
use serde_json::{json, Value};
use std::{path::Path, process::Command};

fn git(dir: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(dir)
        .args(["-c", "user.name=Fixture"])
        .args(["-c", "user.email=fixture@example.test"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn script(path: &Path, reply: &Value) {
    let text = format!(
        "#!/bin/sh\ncat >/dev/null\nprintf '%s' '{}'\n",
        reply.to_string().replace('\'', "'\\''")
    );
    pg_worker_core::executable_test_support::write_private_executable(path, &text);
}

fn witness(program: &Path, report: &Path, frame: &str) {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/review_inline_witness.rs");
    let status = Command::new("rustc")
        .args(["--edition", "2021", "-o"])
        .arg(program)
        .arg(source)
        .env("WITNESS_OUT", report)
        .env("WITNESS_FRAME", frame)
        .status()
        .unwrap();
    assert!(status.success(), "the fixture reviewer compiles");
}

#[test]
fn reviewer_process_witnesses_pinned_detached_remote_free_checkout() {
    let state = TempDir::new();
    let repo = state.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("changed.txt"), "change\n").unwrap();
    git(&repo, &["add", "changed.txt"]);
    git(&repo, &["commit", "-qm", "head"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    // The source has a remote and its branch moves on, while the reviewed worktree stays pinned.
    git(&repo, &["remote", "add", "origin", "."]);
    git(&repo, &["commit", "--allow-empty", "-qm", "later"]);
    git(&repo, &["checkout", "-q", "--detach", &head]);
    let stamps = repo.join(".git/fast-checks");
    std::fs::create_dir(&stamps).unwrap();
    std::fs::write(stamps.join(&head), "green").unwrap();

    let response = format!(
        "No findings in changed.txt:1.\nFILES READ: changed.txt\nHEAD: {head}\nVERDICT: PASS\nTEST_GAMING: no\n"
    );
    let frame = json!({"event":"result", "result":{"status":"SUCCESS", "response":response}});
    let program = state.path().join("isolated-tools/agy");
    let report = state.path().join("witness.txt");
    let leg = json!({"id":"agy-gemini-4-hydrogen-high", "model":"gemini-4-hydrogen-high", "harness":"agy", "family":"gemini"});
    let route = state.path().join("route");
    script(&route, &json!({"first_leg":leg, "legs":[leg]}));
    review_registry::write(&state.path().join("config"), "local", state.path(), &repo);
    let socket = state.path().join("socket");
    let spawnd = binary::spawnd();
    let mut daemon = Command::new(spawnd);
    let policy = test_python::cargo_binary("plangraph").expect("the checkout’s routing policy CLI");
    placement::isolate(&mut daemon, state.path());
    std::os::unix::fs::symlink(spawnd, state.path().join("isolated-tools/pg-spawnd")).unwrap();
    witness(&program, &report, &frame.to_string());
    let child = daemon
        .args(["serve", "--no-scope", "--host-id", "local", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(state.path())
        .env("PG_SPAWND_ADAPTER", &route)
        .env(
            "PYTHONPATH",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src"),
        )
        .env("PG_SPAWND_PYTHON", test_python::command().get_program())
        .env("PLANGRAPH_BIN", policy)
        .env(
            "PLANGRAPH_CARGO_TARGET_DIR",
            state.path().join("cargo-target"),
        )
        .env(
            "PLANGRAPH_BUILD_MOUNTS",
            state.path().join("missing-build-mounts"),
        )
        .env("PLANGRAPH_OMNIROUTE_LEG_STATE", "0")
        .env("PLANGRAPH_RELIABILITY_LEG_REF", "on")
        .env("PLANGRAPH_RELIABILITY_INLINE_REVIEW_DIFF", "on")
        .spawn()
        .unwrap();
    let _guard = ChildGuard { child };
    let mut client = McpClient::connect(&socket);
    client.set_response_timeout(std::time::Duration::from_secs(45));
    client.initialize();
    let reply = client.request(
        "tools/call",
        json!({"name":"plangraph_agent_spawn", "arguments":{
            "role":"review", "writer_families":["openai"], "prompt":"review", "leg":"agy-cli",
            "card":{"item_key":"demo:INLINE", "estimate_tokens":1000, "cwd":repo,
                "diff_ref":{"repo":repo, "base":base, "head":head}},
            "wait_seconds":20, "verbose":true
        }}),
    );
    let record: Value = serde_json::from_str(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}")),
    )
    .unwrap();
    assert_eq!(record["status"], "completed", "{reply}");

    let seen = std::fs::read_to_string(&report).expect("the reviewer process ran");
    let mut lines = seen.lines();
    let cwd = Path::new(lines.next().unwrap());
    let checkout = record["review_checkout"].as_str().unwrap();
    let checkout = Path::new(checkout);
    let parent = checkout.parent().unwrap().canonicalize().unwrap();
    assert_eq!(cwd, parent.join(checkout.file_name().unwrap()), "{seen}");
    assert_ne!(cwd, repo.canonicalize().unwrap(), "{seen}");
    assert_eq!(lines.next(), Some(head.as_str()), "{seen}");
    assert_eq!(lines.next(), Some("detached"), "{seen}");
    assert_eq!(lines.next(), Some(""), "the checkout has no remote: {seen}");
    assert!(!cwd.exists(), "completed review removes its checkout");
}
