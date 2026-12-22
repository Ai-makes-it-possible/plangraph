//! Exercise fresh and retried native review results through the enrolled clients.
use super::{checked_client, common, frame, fs, json, Command, Digest, Fixture, Sha256, Value};
use common::spawnd_socket::{private_socket, StderrLog};
use std::path::{Path, PathBuf};

/// The socket directory is a private child of the disposable fixture root.
#[test]
fn routed_socket_parent_is_private() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let socket = private_socket(root.path());
    assert_ne!(socket.parent().unwrap(), root.path());
    let metadata = fs::metadata(socket.parent().unwrap()).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
}

/// The startup error includes the daemon's actual refusal even before it binds.
#[test]
#[should_panic(expected = "refusing non-socket file at socket path")]
fn routed_socket_reports_daemon_stderr() {
    let root = tempfile::tempdir().unwrap();
    let (stderr, mut daemon, socket) = rejected_daemon(root.path());
    let _client = common::McpClient::connect_daemon(&socket, &mut daemon, &stderr);
}

/// Start a daemon that refuses a regular file at the requested socket path.
fn rejected_daemon(root: &Path) -> (StderrLog, common::ChildGuard, PathBuf) {
    let socket = private_socket(root);
    fs::write(&socket, b"not a socket").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command
        .args(["serve", "--no-scope", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(root);
    let (stderr, daemon) = common::ChildGuard::spawn_socket(&mut command, &socket);
    (stderr, daemon, socket)
}

/// A failure outside the connection wait still exposes the daemon's diagnostics.
#[test]
fn routed_socket_reports_stderr_after_assertion_failure() {
    const CHILD: &str = "PLANGRAPH_TEST_LATE_SOCKET_FAILURE";
    if std::env::var_os(CHILD).is_some() {
        let root = tempfile::tempdir().unwrap();
        let (_stderr, mut daemon, _) = rejected_daemon(root.path());
        assert!(
            daemon.child.wait().unwrap().success(),
            "deliberate assertion after daemon launch"
        );
        return;
    }

    let output = common::output(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "route::routed_socket_reports_stderr_after_assertion_failure",
                "--nocapture",
            ])
            .env(CHILD, "1"),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("deliberate assertion after daemon launch"));
    assert!(
        stderr.contains("refusing non-socket file at socket path"),
        "{stderr}"
    );
}

/// Start a real supervised MCP review route with a disposable witnessed harness.
pub(super) fn check_fresh_and_retried_routes() {
    for retry in [false, true] {
        checked_routed_result(retry);
    }
}

/// Check a fresh result or one reached through quota fallthrough.
fn checked_routed_result(retry: bool) {
    use pg_worker_core::{executable_test_support::write_private_executable, git_test_support};
    use std::time::Duration;

    let fixture = Fixture::new();
    let repo = fixture.root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "fixture Git command failed: {args:?}"
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(repo.join("sample.rs"), "fn witness() {}\n").unwrap();
    git(&["add", "sample.rs"]);
    git(&["commit", "-qm", "fixture"]);
    let head = git(&["rev-parse", "HEAD"]);
    fs::create_dir(repo.join(".git/fast-checks")).unwrap();
    fs::write(repo.join(".git/fast-checks").join(&head), "green").unwrap();
    super::review_registry::write(
        fixture.config.parent().unwrap(),
        "owner",
        &fixture.state,
        &repo,
    );
    pg_worker_core::run::record_io::atomic_write_private(
        &fixture.config.join("result-grants.json"),
        json!({"version":1,"grants":[{"issuer_host":"requester","principal_id":"fixture",
            "grant_id":"grant-one","scope":{"version":1,"kind":"review","item_key":"demo:CHECKED","head":head}}]}).to_string().as_bytes()
    ).unwrap();

    let answer = format!("FILES READ: sample.rs\nTESTS: cargo test -p fixture: ok\nHEAD: {head}\nVERDICT: PASS\nTEST_GAMING: no\n");
    let init = json!({"type":"system","subtype":"init","model":"claude-sonnet-5-5-high"});
    let done = json!({"type":"result","is_error":false,"result":answer});
    let program = fixture.root.path().join("reviewer");
    write_private_executable(
        &program,
        format!("#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '{init}' '{done}'\n"),
    );
    let leg = json!({"id":"claude-sonnet-5-5-high","model":"claude-sonnet-5-5-high","harness":"claude","family":"claude"});
    let route = fixture.root.path().join("route");
    let legs = if retry {
        vec![
            json!({"id":"free","model":"free","harness":"free","family":"deepseek"}),
            leg,
        ]
    } else {
        vec![leg]
    };
    let plan = json!({"first_leg":legs[0],"legs":legs});
    write_private_executable(&route, format!("#!/bin/sh\nprintf '%s' '{plan}'\n"));
    let launch = fixture.root.path().join("launch");
    let launch_doc = json!({"argv":[program,"--input-format","stream-json"],"cwd":repo,"env":{},
        "stdin":format!("{}\n",json!({"event":"user","message":{"role":"user","content":"review"}})),"prompt":"review"});
    let launch_script = if retry {
        let quota = json!({"argv":["/bin/sh","-c",
            "echo \"RESOURCE_EXHAUSTED (code 429): Individual quota reached\" >&2; exit 1"],
            "cwd":repo,"env":{},"stdin":"review","prompt":"review"});
        format!("#!/bin/sh\nrequest=$(cat)\ncase \"$request\" in *claude-sonnet-5-5-high*) printf '%s' '{launch_doc}';; *) printf '%s' '{quota}';; esac\n")
    } else {
        format!("#!/bin/sh\ncat >/dev/null\nprintf '%s' '{launch_doc}'\n")
    };
    write_private_executable(&launch, &launch_script);
    let socket = private_socket(fixture.root.path());
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command
        .args(["serve", "--no-scope", "--host-id", "owner", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(&fixture.state)
        .env_remove("PG_SPAWND_INSTALLED_LAUNCHER")
        .env("XDG_CONFIG_HOME", fixture.config.parent().unwrap())
        .env("PG_SPAWND_ADAPTER", route)
        .env("PG_SPAWND_LAUNCH_CMD", launch)
        .env("PLANGRAPH_RELIABILITY_LEG_REF", "on")
        .env("PLANGRAPH_RELIABILITY_INLINE_REVIEW_DIFF", "on");
    let (stderr, mut daemon) = common::ChildGuard::spawn_socket(&mut command, &socket);
    let mut client = common::McpClient::connect_daemon(&socket, &mut daemon, &stderr);
    client.set_response_timeout(Duration::from_secs(45));
    client.initialize();
    let mut request = json!({"name":"plangraph_agent_spawn","arguments":{
            "role":"review","writer_families":["openai"],"prompt":"review",
            "card":{"item_key":"demo:CHECKED","estimate_tokens":1000,"cwd":repo,
                 "diff_ref":{"repo_id":"demo","base_sha":base,"head_sha":head}},"wait_seconds":20,"verbose":true
    }});
    if !retry {
        request["arguments"]["leg"] = json!("claude-cli");
    }
    let reply = client.request("tools/call", request);
    let record: Value = serde_json::from_str(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}")),
    )
    .unwrap();
    assert_eq!(record["status"], "completed", "{record}");
    assert_eq!(
        record["attempts"].as_array().unwrap().len(),
        1 + usize::from(retry)
    );
    let run = record["run_id"].as_str().unwrap();
    let lookup = fixture.invoke_run(run, "resolve", Value::Null, &head);
    let (header, _) = frame(&lookup);
    assert_eq!(header["complete"], true);
    assert_eq!(header["attempt"]["attempt_id"], 1 + usize::from(retry));
    if retry {
        let old = fixture.invoke_run(run, "fetch", json!({"attempt_id":1}), &head);
        assert!(!old.status.success() && old.stdout.is_empty());
    }
    let fetched = fixture.invoke_run(run, "fetch", header["attempt"].clone(), &head);
    let (header, body) = frame(&fetched);
    assert_eq!(header["digest"], format!("{:x}", Sha256::digest(body)));
    assert_eq!(header["byte_length"], body.len());
    let result: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(result["witness"]["family"], "anthropic");
    assert_eq!(result["witness"]["kind"], "cli_reported");
    assert_eq!(result["witness"]["finish_reason"], "stop");
    assert_eq!(
        result["answer_digest"],
        format!("{:x}", Sha256::digest(answer.as_bytes()))
    );
    assert_eq!(result["head"], head);
    assert_eq!(result["answer"], answer);
    let client = checked_client::installed(&fixture, run, &head);
    assert!(
        client.status.success(),
        "{}",
        String::from_utf8_lossy(&client.stderr)
    );
    let through_client: Value = serde_json::from_slice(&client.stdout).unwrap();
    assert_eq!(through_client["answer"], answer);
    assert_eq!(through_client["artifact_digest"], header["digest"]);
    let through_mcp = checked_client::mcp(&fixture, &socket, run, &head);
    assert_eq!(through_mcp, through_client);
    let unenrolled = client_without_checked_grant(&socket, run, &head);
    assert!(
        unenrolled["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("checked result grant unavailable"),
        "{unenrolled}"
    );
}

/// Contact the ordinary daemon without an inherited result handle.
fn client_without_checked_grant(socket: &Path, run: &str, head: &str) -> Value {
    let mut client = common::McpClient::connect(socket);
    client.initialize();
    client.request(
        "tools/call",
        json!({"name":"plangraph_agent_result","arguments":{
            "run_id":run,"checked_item":"demo:CHECKED","checked_head":head
        }}),
    )
}
