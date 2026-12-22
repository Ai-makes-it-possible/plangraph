//! Exercise the installed exact-ID owner wire with disposable signing and run state.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::json;
#[cfg(unix)]
use serde_json::Value;
#[cfg(unix)]
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

#[cfg(unix)]
#[path = "common/checked_run_result_client.rs"]
mod checked_client;
#[cfg(unix)]
mod common;
#[cfg(unix)]
#[path = "../../test_support/review_registry.rs"]
mod review_registry;
#[cfg(unix)]
#[path = "common/checked_run_result_route.rs"]
mod route;

/// Start supervised fresh and retried review attempts through a disposable harness.
#[cfg(unix)]
#[test]
fn routed_review_returns_checked_owner_result() {
    route::check_fresh_and_retried_routes();
}

#[cfg(unix)]
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
struct Fixture {
    root: tempfile::TempDir,
    config: PathBuf,
    state: PathBuf,
    artifact: PathBuf,
    head: String,
}

#[cfg(unix)]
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
#[cfg(unix)]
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
#[cfg(unix)]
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
#[cfg(unix)]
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

/// A platform without owner configuration ACL verification refuses the exact door.
#[cfg(windows)]
#[test]
fn checked_owner_refuses_when_trust_permissions_are_unsupported() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("plangraph");
    std::fs::create_dir(&config).unwrap();
    std::fs::write(
        config.join("result-trust.json"),
        json!({
            "version":1,"local_host":"owner","signing_identity_file":"fixture",
            "issuers":{"requester":{"principal":"issuer","key":"fixture"}}
        })
        .to_string(),
    )
    .unwrap();
    let request = json!({"version":1,"assertion_b64":STANDARD.encode(br#"{"issuer_host":"requester"}"#),
        "signature_b64":STANDARD.encode(b"fixture")});
    let output = exchange(
        Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .args(["result-owner", "--stdio"])
            .env("XDG_CONFIG_HOME", root.path()),
        request.to_string().as_bytes(),
    );
    assert!(!output.status.success() && output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("result service configuration unavailable"));
}
