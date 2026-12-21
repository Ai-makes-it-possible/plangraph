//! Exercise the installed exact-ID owner wire with disposable signing and run state.
#![cfg(unix)]
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

#[path = "common/checked_run_result_client.rs"]
mod checked_client;
#[cfg(unix)]
mod common;

struct Fixture {
    root: tempfile::TempDir,
    config: PathBuf,
    state: PathBuf,
    artifact: PathBuf,
    head: String,
}

impl Fixture {
    /// Set up a private owner state and a single current scope.
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config/plangraph");
        let state = root.path().join("state");
        let run = state.join("runs/run-seat");
        pg_worker_core::run::record_io::ensure_private_dir(&config).unwrap();
        fs::create_dir_all(&run).unwrap();
        let key = config.join("identity");
        assert!(Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .unwrap()
            .success());
        let public = fs::read_to_string(config.join("identity.pub")).unwrap();
        let head = "a".repeat(40);
        let base = "b".repeat(40);
        let diff = "c".repeat(64);
        let scope = json!({"version":1,"kind":"review","item_key":"demo:CHECKED","head":head});
        pg_worker_core::run::record_io::atomic_write_private(
            &config.join("result-trust.json"),
            json!({
                "version":1,"local_host":"owner","signing_identity_file":"identity",
                "issuers":{"requester":{"principal":"issuer","key":public.trim()}}
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        pg_worker_core::run::record_io::atomic_write_private(
            &config.join("result-grants.json"),
            json!({"version":1,"grants":[{
                "issuer_host":"requester","principal_id":"fixture","grant_id":"grant-one","scope":scope
            }]}).to_string().as_bytes()
        ).unwrap();
        let answer =
            format!("HEAD: {head}\nFILES READ: sample.rs\nVERDICT: PASS\nTEST_GAMING: no\n");
        let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
        let witness = json!({"kind":"cli_reported","model":"claude-sonnet-5-5","family":"anthropic","finish_reason":"stop"});
        let body = json!({
            "version":1,"owner":"owner","run_id":"run-seat","generation":null,"attempt":1,
            "repository":"demo","item_keys":["demo:CHECKED"],"base":base,"head":head,"diff_digest":diff,
            "part":null,"witness":witness,"verdict":"PASS","answer":answer,"answer_bytes":answer.len(),
            "answer_digest":digest(answer.as_bytes())
        }).to_string();
        let artifact = run.join("checked-review-1.json");
        fs::write(&artifact, &body).unwrap();
        let binding = json!({"base_sha":base,"head_sha":head,"diff_sha256":diff});
        fs::write(run.join("record.json"), json!({
            "run_id":"run-seat","role":"review","status":"completed","exit_code":0,
            "host":"owner","item_key":"demo:CHECKED","head_sha":head,"checked_review_repository":"demo",
            "review_binding":binding,"completion":{"review_binding":binding},
            "attempts":[{"status":"completed","witness_kind":"cli_reported","served_model":"claude-sonnet-5-5",
                        "served_family":"anthropic","finish_reason":"stop"}],
            "checked_review_result":{"version":1,"attempt":1,"artifact_digest":digest(body.as_bytes()),
                                     "answer_bytes":answer.len(),"answer_digest":digest(answer.as_bytes())}
        }).to_string()).unwrap();
        Self {
            root,
            config,
            state,
            artifact,
            head,
        }
    }

    /// Sign exact assertion bytes and pass the envelope through the installed command.
    fn invoke(&self, operation: &str, attempt: Value, head: &str) -> Output {
        self.invoke_run("run-seat", operation, attempt, head)
    }

    fn invoke_run(&self, run: &str, operation: &str, attempt: Value, head: &str) -> Output {
        self.invoke_audience(run, operation, attempt, head, "owner")
    }

    /// Send a signed request for the specified owner so audience refusal is observable.
    fn invoke_audience(
        &self,
        run: &str,
        operation: &str,
        attempt: Value,
        head: &str,
        audience: &str,
    ) -> Output {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let assertion = json!({
            "version":1,"issuer_host":"requester","audience_host":audience,"principal_id":"fixture",
            "grant_id":"grant-one","operation":operation,"run_id":run,"generation":null,
            "attempt":attempt,"scope":{"version":1,"kind":"review","item_key":"demo:CHECKED","head":head},
            "issued_at":now,"expires_at":now+60,"request_id":"request-one"
        }).to_string();
        let mut signer = Command::new("ssh-keygen");
        signer
            .args(["-Y", "sign", "-n", "plangraph-result-v1", "-f"])
            .arg(self.config.join("identity"));
        let signature = exchange(&mut signer, assertion.as_bytes());
        assert!(signature.status.success());
        let envelope = json!({"version":1,"assertion_b64":STANDARD.encode(&assertion),
                             "signature_b64":STANDARD.encode(&signature.stdout)})
        .to_string();
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
        command
            .args(["result-owner", "--stdio"])
            .env_remove("PG_SPAWND_INSTALLED_LAUNCHER")
            .env("XDG_CONFIG_HOME", self.root.path().join("config"))
            .env("PLANGRAPH_SPAWN_STATE", &self.state);
        exchange(&mut command, envelope.as_bytes())
    }
}

/// Start a real supervised MCP review route with a disposable witnessed harness.
#[cfg(unix)]
#[test]
fn routed_review_returns_checked_owner_result() {
    for retry in [false, true] {
        checked_routed_result(retry);
    }
}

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
    fs::write(
        fixture.config.join("hosts.json"),
        json!({
            "version":1,"self":"owner","hosts":[{"id":"owner","repos":{"demo":{"root":repo}}}]
        })
        .to_string(),
    )
    .unwrap();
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
        &format!("#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '{init}' '{done}'\n"),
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
    write_private_executable(&route, &format!("#!/bin/sh\nprintf '%s' '{plan}'\n"));
    let launch = fixture.root.path().join("launch");
    let launch_doc = json!({"argv":[program,"--input-format","stream-json"],"cwd":repo,"env":{},
        "stdin":format!("{}\n",json!({"event":"user","message":{"role":"user","content":"review"}})),"prompt":"review"});
    let launch_script = if retry {
        let quota = json!({"argv":["/bin/sh","-c",
            "echo RESOURCE_EXHAUSTED Individual quota reached >&2; exit 1"],
            "cwd":repo,"env":{},"stdin":"review","prompt":"review"});
        format!("#!/bin/sh\nrequest=$(cat)\ncase \"$request\" in *claude-sonnet-5-5-high*) printf '%s' '{launch_doc}';; *) printf '%s' '{quota}';; esac\n")
    } else {
        format!("#!/bin/sh\ncat >/dev/null\nprintf '%s' '{launch_doc}'\n")
    };
    write_private_executable(&launch, &launch_script);
    let socket = fixture.root.path().join("socket");
    let child = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args(["serve", "--no-scope", "--host-id", "owner", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(&fixture.state)
        .env_remove("PG_SPAWND_INSTALLED_LAUNCHER")
        .env("XDG_CONFIG_HOME", fixture.config.parent().unwrap())
        .env("PG_SPAWND_ADAPTER", route)
        .env("PG_SPAWND_LAUNCH_CMD", launch)
        .env("PLANGRAPH_RELIABILITY_LEG_REF", "on")
        .env("PLANGRAPH_RELIABILITY_INLINE_REVIEW_DIFF", "on")
        .spawn()
        .unwrap();
    let _guard = common::ChildGuard { child };
    let mut client = common::McpClient::connect(&socket);
    client.set_response_timeout(Duration::from_secs(45));
    client.initialize();
    let mut request = json!({"name":"plangraph_agent_spawn","arguments":{
            "role":"review","writer_families":["openai"],"prompt":"review",
            "card":{"item_key":"demo:CHECKED","estimate_tokens":1000,"cwd":repo,
                 "diff_ref":{"repo":repo,"base":base,"head":head}},"wait_seconds":20,"verbose":true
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

/// Send a complete bounded request and collect the child response.
fn exchange(command: &mut Command, request: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(request).unwrap();
    child.wait_with_output().unwrap()
}

/// Split the owner response at the encoded header length.
fn frame(output: &Output) -> (Value, &[u8]) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let length = u32::from_be_bytes(output.stdout[..4].try_into().unwrap()) as usize;
    let header = serde_json::from_slice(&output.stdout[4..4 + length]).unwrap();
    (header, &output.stdout[4 + length..])
}

/// An authorized owner resolve delivers metadata and fetch delivers exact checked bytes.
#[test]
fn checked_owner_result_uses_signed_exact_attempt_scope() {
    let fixture = Fixture::new();
    let resolve = fixture.invoke("resolve", Value::Null, &fixture.head);
    let (header, body) = frame(&resolve);
    assert_eq!(header["attempt"], json!({"attempt_id":1}));
    assert_eq!(header["complete"], true);
    assert!(body.is_empty());
    let fetch = fixture.invoke("fetch", header["attempt"].clone(), &fixture.head);
    let (header, body) = frame(&fetch);
    assert_eq!(header["owner"], "owner");
    assert_eq!(header["digest"], format!("{:x}", Sha256::digest(body)));
    assert_eq!(body, fs::read(&fixture.artifact).unwrap());
}

/// Old attempts, foreign scopes, retired grants and corrupted artifacts expose no body.
#[test]
fn checked_owner_refuses_stale_or_unauthorized_result() {
    let fixture = Fixture::new();
    let current = json!({"attempt_id":1});
    let control = fixture.invoke("fetch", current.clone(), &fixture.head);
    assert!(!frame(&control).1.is_empty());
    for (attempt, head) in [
        (json!({"attempt_id":2}), fixture.head.clone()),
        (current.clone(), "d".repeat(40)),
    ] {
        let refusal = fixture.invoke("fetch", attempt, &head);
        assert!(!refusal.status.success());
        assert!(refusal.stdout.is_empty());
    }
    let wrong_owner =
        fixture.invoke_audience("run-seat", "fetch", current.clone(), &fixture.head, "other");
    assert!(!wrong_owner.status.success() && wrong_owner.stdout.is_empty());
    assert!(String::from_utf8_lossy(&wrong_owner.stderr).contains("invalid result assertion"));
    let path = fixture.artifact.with_file_name("record.json");
    let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (key, value, message) in [
        (
            "origin_receipt",
            json!(true),
            "result owner or scope does not match",
        ),
        (
            "status",
            json!("running"),
            "checked result evidence is absent or invalid",
        ),
        (
            "attempts",
            json!([original["attempts"][0], original["attempts"][0]]),
            "result attempt is stale",
        ),
    ] {
        let mut record = original.clone();
        record[key] = value;
        fs::write(&path, record.to_string()).unwrap();
        let failed = fixture.invoke("fetch", current.clone(), &fixture.head);
        assert!(failed.stdout.is_empty() && !failed.status.success());
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(stderr.contains(message), "{stderr}");
        assert!(!stderr.contains("FILES READ") && !stderr.contains("signature_b64"));
    }
    fs::write(path, original.to_string()).unwrap();
    let ungranted = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
        .args([
            "result",
            "run-seat",
            "--checked-item",
            "demo:CHECKED",
            "--checked-head",
            &fixture.head,
        ])
        .env_remove("PLANGRAPH_RESULT_HANDLE")
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
        .output()
        .unwrap();
    assert!(!ungranted.status.success() && ungranted.stdout.is_empty());
    assert!(String::from_utf8_lossy(&ungranted.stderr).contains("checked result grant unavailable"));

    fs::write(&fixture.artifact, "{}").unwrap();
    let refusal = fixture.invoke("fetch", current.clone(), &fixture.head);
    assert!(!refusal.status.success());
    assert!(refusal.stdout.is_empty());
    let resolve = fixture.invoke("resolve", Value::Null, &fixture.head);
    let (header, body) = frame(&resolve);
    assert_eq!(header["complete"], false);
    assert!(body.is_empty());
    fs::remove_file(fixture.config.join("result-grants.json")).unwrap();
    let refusal = fixture.invoke("resolve", Value::Null, &fixture.head);
    assert!(!refusal.status.success());
    assert!(refusal.stdout.is_empty());
}
