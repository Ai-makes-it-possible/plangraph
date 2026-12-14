use std::fs;
use std::path::Path;
use std::process::{Command, Output};

/// Run the installed CLI shape with an isolated working directory and configuration.
fn spec(repo: &Path, args: &[&str]) -> Output {
    spec_command(repo, args).output().unwrap()
}

/// Prepare a CLI invocation so a fixture can supply its own Keeper endpoint.
fn spec_command(repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(repo)
        .env("PLANGRAPH_ENV_FILE", repo.join("isolated.env"))
        .args(["spec"])
        .args(args);
    command
}

/// Create a base commit in a private repository for staged spec files.
fn fixture_repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    for args in [
        ["init", "-q"].as_slice(),
        &["commit", "--allow-empty", "-qm", "base"],
    ] {
        assert!(Command::new("git")
            .envs([
                ("GIT_AUTHOR_NAME", "Fixture"),
                ("GIT_AUTHOR_EMAIL", "fixture@example.test"),
                ("GIT_COMMITTER_NAME", "Fixture"),
                ("GIT_COMMITTER_EMAIL", "fixture@example.test"),
            ])
            .current_dir(root)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    repo
}

/// Start a spec from one YAML item, preserving its link and identifying missing design inputs.
#[test]
fn spec_start_generates_rows_and_names_missing_inputs() {
    let repo = fixture_repo();
    let root = repo.path();
    let plan = "items:\n- id: SAMPLE\n  title: Keep the fixture\n  evidence_after_deploy: no deploy needed for the fixture\n  files: [src/lib.rs]\n  checks:\n  - test: 'cargo target fixture::keeps_input'\n    entry: src/lib.rs::keep_input\n    result: Input remains available\n    command: cargo test --test fixture keeps_input\n- id: DRAFT\n  title: Fill in the design\n";
    fs::write(root.join("plan.yaml"), plan).unwrap();
    let args = ["start", "demo:SAMPLE", ".", "plan.yaml"];
    for _ in 0..2 {
        let result = spec(root, &args);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let markdown = fs::read_to_string(root.join("docs/specs/SAMPLE.md")).unwrap();
    let digest = pg_sha(plan);
    assert!(markdown.contains(&format!("plan.yaml#SAMPLE SHA-256 {digest}")));
    assert!(markdown.contains("X1. E1, changed. cargo target fixture::keeps_input"));
    let tree = fs::read_to_string(root.join("docs/specs/SAMPLE.tree.tsv")).unwrap();
    assert!(tree.contains("src/lib.rs\twrite\tyes\tE1\tpredicted"));

    let result = spec(root, &["start", "demo:DRAFT", ".", "plan.yaml"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let draft = fs::read_to_string(root.join("docs/specs/DRAFT.md")).unwrap();
    assert!(draft.contains("Name the files and entry points"));
    assert!(draft.contains("Name the checks and observable results"));
    assert!(!draft.contains("- X1."));
}

/// Link both references with one edit while preserving the existing multiline note.
#[test]
fn spec_start_links_keeper_references_without_replacing_the_note() {
    use serde_json::{json, Value};
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::TcpListener;

    let repo = fixture_repo();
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

/// Compute the digest independently over the exact plan document bytes.
fn pg_sha(plan: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(plan.as_bytes()))
}
