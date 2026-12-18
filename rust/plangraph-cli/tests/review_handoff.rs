use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// Invoke the real review command with isolated local inputs.
fn run(args: &[&str]) -> Output {
    let telemetry = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .arg("review")
        .args(args)
        .env("XDG_STATE_HOME", telemetry.path())
        .output()
        .unwrap()
}

/// Save the terminal answer used by the attended publisher.
fn record(state: &Path, id: &str, body: &str, head: &str, status: &str) {
    let dir = state.join("runs").join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("record.json"),
        json!({
            "run_id": id, "role": "review", "status": status, "exit_code": 0,
            "head_sha": head, "ended": 1.0, "stdout_tail": body,
            "chosen_leg": {"harness": "codex"},
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("live.log"),
        format!(
            "{}\n{}\n{}\n",
            json!({"type":"turn.started"}),
            json!({"type":"item.completed", "item":{"type":"agent_message", "text":body}}),
            json!({"type":"turn.completed"}),
        ),
    )
    .unwrap();
}

/// Ask the publisher to bind the saved run to the expected candidate and destination.
fn publish(state: &Path, id: &str, path: &Path) -> Output {
    run(&[
        "publish-seat",
        "--state",
        state.to_str().unwrap(),
        "--run-id",
        id,
        "--head",
        HEAD,
        "--out",
        path.to_str().unwrap(),
    ])
}

/// Collect the manifest without allowing a partial fix brief to replace prior output.
fn collect(dir: &Path, manifest: &Value) -> Output {
    let path = dir.join("manifest.json");
    fs::write(&path, manifest.to_string()).unwrap();
    run(&[
        "collect-fix",
        "--manifest",
        path.to_str().unwrap(),
        "--out",
        dir.join("fix.md").to_str().unwrap(),
    ])
}

/// Decode the CLI output so tests can assert the exact failed seat IDs.
fn result(output: &Output, code: i32) -> Value {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// A completed negative answer is publishable on exit 1, but an approval still requires exit 0.
#[test]
fn completed_negative_exit_can_publish_for_collect_fix() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let id = "run-negative";
    let out = dir.join("seat.txt");
    let saved = dir.join("runs").join(id).join("record.json");
    for (verdict, exit) in [("REQUEST_CHANGES", 0), ("PASS", 2)] {
        let body =
            format!("FILES READ: src/lib.rs\nTEST-GAMING: no\nHEAD: {HEAD}\nVERDICT: {verdict}\n");
        record(&dir, id, &body, HEAD, "completed");
        let mut row: Value = serde_json::from_slice(&fs::read(&saved).unwrap()).unwrap();
        row["exit_code"] = 1.into();
        fs::write(&saved, row.to_string()).unwrap();
        let published = publish(&dir, id, &out);
        assert_eq!(published.status.code(), Some(exit), "{published:?}");
        if verdict == "PASS" {
            assert!(String::from_utf8_lossy(&published.stderr)
                .contains("review exit status does not support its verdict"));
        }
    }
}

/// Markdown declarations count wherever they occur outside quoted material.
#[test]
fn attended_head_declarations_share_review_markdown_syntax() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let out = dir.join("seat.txt");
    let id = "run-decorated";
    let body = |heads: &str| format!("{heads}\nVERDICT: REQUEST_CHANGES\n");
    for conflicting in [
        format!("**HEAD:** {OTHER}"),
        format!("- HEAD: {OTHER}"),
        format!("HEAD : {OTHER}"),
        "**HEAD:**".into(),
        format!("- HEAD: {HEAD} or {OTHER}"),
    ] {
        for heads in [
            format!("{conflicting}\nHEAD: {HEAD}"),
            format!("HEAD: {HEAD}\n{conflicting}"),
        ] {
            record(&dir, id, &body(&heads), HEAD, "completed");
            let refusal = publish(&dir, id, &out);
            assert_eq!(refusal.status.code(), Some(2), "{refusal:?}");
            assert!(String::from_utf8_lossy(&refusal.stderr).contains("no exact HEAD"));
            assert!(!out.exists());
        }
    }

    for declaration in [
        format!("**HEAD:** `{HEAD}`"),
        format!("- HEAD: {HEAD}"),
        format!("HEAD : {HEAD}"),
        format!("**HEAD: {HEAD}**"),
    ] {
        let heads = format!("> HEAD: {OTHER}\n```\n- HEAD: {OTHER}\n```\n{declaration}");
        record(&dir, id, &body(&heads), HEAD, "completed");
        assert_eq!(result(&publish(&dir, id, &out), 0)["head"], HEAD);
    }
}

/// A failed artifact lookup reports the filesystem error and the missing path.
#[test]
fn attended_publish_reports_missing_artifact() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let id = "run-missing";
    let body = format!("HEAD: {HEAD}\nVERDICT: REQUEST_CHANGES\n");
    record(&dir, id, &body, HEAD, "completed");
    let artifact = dir.join("runs").join(id).join("live.log");
    fs::remove_file(&artifact).unwrap();
    let error = artifact.canonicalize().unwrap_err();
    let refusal = publish(&dir, id, &dir.join("seat.txt"));
    assert_eq!(refusal.status.code(), Some(2), "{refusal:?}");
    let expected = format!("{}: {error}", artifact.display());
    assert!(String::from_utf8_lossy(&refusal.stderr).contains(&expected));
}

/// Incomplete and stale seats are retried individually before publishing a single brief.
#[test]
fn attended_collection_retries_only_failed_exact_head_seats() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let one = dir.join("one.txt");
    let two = dir.join("two.txt");
    let pass = format!(
        "First seat\nFILES READ: src/lib.rs\nTEST-GAMING: no\nHEAD: {HEAD}\nVERDICT: ACCEPT\n"
    );
    let changes = format!("Second seat\nHEAD: {HEAD}\nVERDICT: REQUEST_CHANGES\n");
    record(&dir, "run-one", &pass, HEAD, "completed");
    let one_receipt = result(&publish(&dir, "run-one", &one), 0);
    for (body, status) in [
        (changes.clone(), "running"),
        (changes.replace(HEAD, OTHER), "completed"),
        (format!("HEAD: {OTHER}\n{changes}"), "completed"),
        (
            changes.replace(HEAD, &format!("{HEAD} or {OTHER}")),
            "completed",
        ),
    ] {
        record(&dir, "run-two", &body, HEAD, status);
        assert_eq!(publish(&dir, "run-two", &two).status.code(), Some(2));
        assert!(!two.exists());
    }
    record(&dir, "run-two", &changes, HEAD, "completed");
    let live = dir.join("runs/run-two/live.log");
    let content = fs::read_to_string(&live).unwrap();
    let mut frames: Vec<_> = content.lines().collect();
    assert_eq!(frames.pop(), Some(r#"{"type":"turn.completed"}"#));
    for ending in ["\n", "\r\n"] {
        fs::write(&live, frames.join(ending) + ending).unwrap();
        assert_eq!(publish(&dir, "run-two", &two).status.code(), Some(2));
        assert!(!two.exists());
    }
    let broken = format!("RUN ID: run-two\n{}", "x".repeat(63));
    assert_eq!(broken.len(), 79);
    fs::write(&two, &broken).unwrap();
    let mut manifest = json!({"head": HEAD, "seats": [
        {"id": "one", "path": one, "receipt": one_receipt},
        {"id": "two", "path": two, "receipt": {"path": two, "bytes": broken.len(),
            "sha256": format!("{:x}", Sha256::digest(&broken)), "run_id": "run-two",
            "head": HEAD, "verdict": "REQUEST_CHANGES"}}
    ]});
    assert_eq!(
        result(&collect(&dir, &manifest), 1)["failed"],
        json!(["two"])
    );
    assert!(!dir.join("fix.md").exists());
    manifest["seats"][1]["receipt"] = Value::Null;
    assert_eq!(
        result(&collect(&dir, &manifest), 1)["failed"],
        json!(["two"])
    );
    record(&dir, "run-two", &changes, HEAD, "completed");
    manifest["seats"][1]["receipt"] = result(&publish(&dir, "run-two", &two), 0);
    assert_eq!(
        result(&collect(&dir, &manifest), 0)["verdict"],
        "REQUEST_CHANGES"
    );
    let brief = fs::read_to_string(dir.join("fix.md")).unwrap();
    assert!(brief.find("First seat").unwrap() < brief.find("Second seat").unwrap());
    record(&dir, "run-two", &pass, HEAD, "completed");
    manifest["seats"][1]["receipt"] = result(&publish(&dir, "run-two", &two), 0);
    assert_eq!(result(&collect(&dir, &manifest), 0)["verdict"], "PASS");
    assert_eq!(fs::read_to_string(dir.join("fix.md")).unwrap(), brief);
    manifest["seats"][1]["id"] = json!("one");
    assert_eq!(collect(&dir, &manifest).status.code(), Some(2));
}

/// A same-length replacement or a different artifact path invalidates the affected slot.
#[test]
fn attended_collection_rejects_recipient_readback_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let seat = dir.join("seat.txt");
    let body = format!("HEAD: {HEAD}\nVERDICT: REQUEST_CHANGES\n");
    record(&dir, "run-seat", &body, HEAD, "completed");
    let receipt = result(&publish(&dir, "run-seat", &seat), 0);
    let bytes = fs::read(&seat).unwrap();
    assert_eq!(receipt["path"], json!(seat));
    assert_eq!(receipt["bytes"], bytes.len());
    assert_eq!(receipt["sha256"], format!("{:x}", Sha256::digest(&bytes)));
    let mut manifest = json!({"head": HEAD, "seats": [
        {"id": "seat", "path": seat, "receipt": receipt}
    ]});
    fs::write(dir.join("fix.md"), "previous").unwrap();
    let wrong_head = String::from_utf8_lossy(&bytes).replace(HEAD, OTHER);
    fs::write(&seat, &wrong_head).unwrap();
    assert_eq!(
        result(&collect(&dir, &manifest), 1)["failed"],
        json!(["seat"])
    );
    manifest["seats"][0]["receipt"]["sha256"] =
        json!(format!("{:x}", Sha256::digest(wrong_head.as_bytes())));
    let refusal = collect(&dir, &manifest);
    assert_eq!(result(&refusal, 1)["failed"], json!(["seat"]));
    assert!(String::from_utf8_lossy(&refusal.stderr).contains("review answer has no exact HEAD"));
    manifest["seats"][0]["receipt"]["sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
    fs::write(&seat, &bytes).unwrap();
    let substitute = dir.join("substitute.txt");
    fs::write(&substitute, bytes).unwrap();
    manifest["seats"][0]["receipt"]["path"] = json!(substitute);
    assert_eq!(
        result(&collect(&dir, &manifest), 1)["failed"],
        json!(["seat"])
    );
    assert_eq!(fs::read_to_string(dir.join("fix.md")).unwrap(), "previous");
}
