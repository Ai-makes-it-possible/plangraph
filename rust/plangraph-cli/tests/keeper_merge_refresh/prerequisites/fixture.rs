//! Reusable digest-correct spec fixture for the CLI and daemon acceptance tests.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

/// Invoke the CLI binary under test in the fixture repository.
pub fn spec(root: &Path, args: &[&str]) -> Output {
    spec_command(root, args).output().unwrap()
}

/// Build the CLI invocation so tests can supply an authenticated fixture endpoint.
pub fn spec_command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(root)
        .env("PLANGRAPH_ENV_FILE", root.join("fixture.env"))
        .arg("spec")
        .args(args);
    command
}

/// Run Git against the private fixture and return its stdout.
pub fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
        ])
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

/// Create a pinned starting revision with the configured default branch name.
pub fn repo() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q", "-b", "main"]);
    git(root.path(), &["commit", "--allow-empty", "-qm", "base"]);
    root
}

/// Generate a packet by invoking the normal authoring entry point.
pub fn scaffold(root: &Path, key: &str) {
    let (_, id) = key.split_once(':').unwrap();
    fs::write(root.join("plan.yaml"), format!(
        "items: [{{id: {id}, title: Fixture, evidence_after_deploy: fixture, files: [src/lib.rs], checks: [{{test: 'cargo target fixture::sample', entry: src/lib.rs, result: Sample, command: sample}}]}}]\n"
    )).unwrap();
    let output = spec(root, &["start", key, ".", "plan.yaml"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Replace paired declarations and recompute the Markdown's exact card digest.
pub fn declarations(root: &Path, id: &str, entries: Option<Value>, prose: &str) {
    let spec = root.join(format!("docs/specs/{id}.md"));
    let card = root.join(format!("docs/specs/{id}.card.yaml"));
    let original_card = fs::read_to_string(&card).unwrap();
    let mut values: Value = serde_json::from_str(&original_card).unwrap();
    match entries {
        Some(entries) => values["prerequisites"] = entries,
        None => {
            values.as_object_mut().unwrap().remove("prerequisites");
        }
    }
    let bytes = values.to_string();
    let digest = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()));
    let prefix = fs::read_to_string(&spec).unwrap().replace("\r\n", "\n");
    let (body, rest) = prefix.split_once("\n## Entry points\n").unwrap();
    let body = body
        .split_once("\n## Dispatch prerequisites\n")
        .map_or(body, |parts| parts.0);
    let section = if prose.is_empty() {
        String::new()
    } else {
        format!("\n## Dispatch prerequisites\n\n{prose}\n")
    };
    let markdown = format!(
        "{}{section}\n## Entry points\n{rest}",
        body.replace(&digest(&original_card), &digest(&bytes))
    );
    fs::write(card, bytes).unwrap();
    fs::write(spec, markdown).unwrap();
}

/// Prepare a typed packet whose item declarations and question IDs have matching prose.
pub fn govern(root: &Path, id: &str, deps: &[&str], questions: &[&str], hold: bool) {
    let mut entries = Vec::new();
    let mut lines = Vec::new();
    for key in deps {
        entries.push(json!({"kind": "item", "key": key}));
        lines.push(format!("- Item {key}"));
    }
    for id in questions {
        entries.push(json!({"kind": "operator_question", "id": id}));
        lines.push(format!("- Operator question {id}"));
    }
    entries.push(json!({"kind": "held_at_dispatch", "value": hold}));
    lines.push(format!("- Held at dispatch {hold}"));
    for id in questions {
        lines.push(format!(
            "\n## Question {id}\n\nChoose A or B. Proposed default is A."
        ));
    }
    declarations(root, id, Some(json!(entries)), &lines.join("\n"));
}

/// Verify the native link path preserves an existing multiline note.
#[allow(dead_code)]
pub fn check_reference_link() {
    use serde_json::{json, Value};
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::TcpListener;

    let repo = repo();
    let root = repo.path();
    fs::write(
        root.join("plan.yaml"),
        "items: [{id: SAMPLE, title: Fixture}]\n",
    )
    .unwrap();
    let token_file = root.join("fixture-token");
    fs::write(&token_file, "fixture-token\n").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let responses = [
            (
                "GET /v1/snapshot?",
                json!({"head_seq": 43, "items": [
                    {"key": "demo:SAMPLE", "state": "open", "note": "line one\nplan_source: old.yaml#SAMPLE\nline two"}
                ]}),
            ),
            ("POST /v1/apply_ops?", json!({"applied": 1})),
        ];
        for (route, response) in responses {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            assert!(first.starts_with(route), "{first}");
            let mut length = 0;
            for header in reader
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
            {
                if let Some(value) = header.strip_prefix("Content-Length: ") {
                    length = value.parse::<usize>().unwrap();
                }
            }
            if route.starts_with("POST") {
                let mut request = vec![0; length];
                reader.read_exact(&mut request).unwrap();
                let request: Value = serde_json::from_slice(&request).unwrap();
                assert_eq!(
                    request,
                    json!({"base_seq": 43, "ops": [{"op": "edit", "key": "demo:SAMPLE", "fields": {
                        "design_ref": "docs/specs/SAMPLE.md",
                        "note": "line one\nline two\nplan_source: plan.yaml#SAMPLE"
                    }}]})
                );
            }
            let body = response.to_string();
            write!(reader.into_inner(),
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()).unwrap();
        }
    });
    let result = spec_command(root, &["start", "demo:SAMPLE", ".", "plan.yaml", "--link"])
        .env("PG_URL", format!("http://{address}"))
        .env("PG_TOKEN_FILE", token_file)
        .env("NO_PROXY", "*")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    server.join().unwrap();
}

/// Write the daemon config with the mode required by the production loader.
#[cfg(unix)]
#[allow(dead_code)]
pub fn keeper_config(config: &Path, repo: &Path, schema: &str, port: u16) {
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(config)
        .unwrap();
    serde_json::to_writer(
        file,
        &json!({
            "pg_schema": schema, "bind": format!("127.0.0.1:{port}"),
            "repos": {"demo": {"path": repo, "ref":"refs/heads/main"}}, "merge_scan": []
        }),
    )
    .unwrap();
}

/// Wait for the native callback to appear on the authenticated ready route.
#[cfg(unix)]
#[allow(dead_code)]
pub fn wait_for_keeper(
    daemon: &mut pg_worker_core::test_process::Child,
    client: &ureq::Agent,
    base: &str,
    token: &str,
) {
    use pg_worker_core::test_process;
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        test_process::checkpoint(deadline).expect("native Keeper did not become ready");
        assert!(!daemon.exited().unwrap(), "native Keeper exited at startup");
        if let Ok(mut reply) = client
            .get(format!("{}/v1/ready?fmt=json", base))
            .header("Authorization", format!("Bearer {}", token))
            .call()
        {
            let body: Value = reply.body_mut().read_json().unwrap();
            if body.get("spec_blocked").is_some() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}
/// Extract the one-time test credential without putting it in assertion output.
#[allow(dead_code)]
pub fn mint(output: Output) -> String {
    assert!(
        output.status.success(),
        "admin setup failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| {
            line.split_once("token (shown once): ")
                .map(|(_, token)| token.to_owned())
        })
        .expect("fixture token missing")
}
/// Build an ordinary Keepable lane definition.
#[allow(dead_code)]
pub fn lane(id: &str) -> Value {
    json!({"project":"demo","id":id,"title":"Test work","description":"Define a fixture lane.",
        "done_criteria":"The fixture records its result.","review_tier":"standard","owner":"fixture-router"})
}

/// Find one committed definition in a full snapshot.
#[allow(dead_code)]
pub fn row<'a>(snapshot: &'a Value, key: &str) -> &'a Value {
    snapshot["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == key)
        .unwrap()
}
