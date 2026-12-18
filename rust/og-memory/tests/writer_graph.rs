//! CLI transport boundary for automation that runs on behalf of writers.
use std::process::Command;

#[test]
fn writer_commands_cannot_fall_back_to_private_transport() {
    for op in ["brief", "submit"] {
        let output = Command::new(env!("CARGO_BIN_EXE_og-memory"))
            .env("XDG_CONFIG_HOME", "/nonexistent/og-memory-fixture")
            .env("OG_MEMORY_BASE_URL", "http://127.0.0.1:1/graphs/plangraph")
            .env("OG_MEMORY_TOKEN_FILE", "/nonexistent/private-fixture-token")
            .env_remove("OG_MEMORY_WRITER_BASE_URL")
            .env_remove("OG_MEMORY_WRITER_TOKEN_FILE")
            .args([op, "--project", "plangraph"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(output.stderr, b"WriterHttpUnconfigured\n");
    }
}

#[test]
fn writer_transport_rejects_private_graph_route_before_opening_token() {
    let output = Command::new(env!("CARGO_BIN_EXE_og-memory"))
        .env("XDG_CONFIG_HOME", "/nonexistent/og-memory-fixture")
        .env(
            "OG_MEMORY_WRITER_BASE_URL",
            "http://127.0.0.1:1/graphs/plangraph",
        )
        .env(
            "OG_MEMORY_WRITER_TOKEN_FILE",
            "/nonexistent/writer-fixture-token",
        )
        .args(["brief", "--project", "plangraph"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stderr, b"InvalidWriterGraph\n");
}

/// A submission carrying a private identifier is refused before any network request.
#[cfg(unix)]
#[test]
fn submit_refuses_private_metadata_before_contacting_graph() {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let fixture = tempfile::tempdir().unwrap();
    let dir = fixture.path();
    let token_path = dir.join("token");
    let mut token = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&token_path)
        .unwrap();
    writeln!(token, "fixture-{}", std::process::id()).unwrap();
    let policy = tempfile::NamedTempFile::new_in(dir).unwrap();
    std::fs::write(policy.path(), "fictional-workspace\n").unwrap();
    let submission = dir.join("submit.jsonl");
    std::fs::write(&submission, serde_json::json!({
        "version": 1, "project": "plangraph", "kind": "Convention",
        "slug": "useful-fact", "content": "Restart before replay.",
        "source": {"type": "run", "path": "docs/Fictional-Workspace/notes.md", "hash": "fixture"},
        "actor": "writer", "relations": []
    }).to_string()).unwrap();
    let submit = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_og-memory"));
        cmd.env(
            "OG_MEMORY_WRITER_BASE_URL",
            "http://127.0.0.1:1/graphs/plangraph-writers",
        )
        .env("OG_MEMORY_WRITER_TOKEN_FILE", &token_path)
        .env("OG_MEMORY_WRITER_PRIVATE_TERMS_FILE", policy.path())
        .args(["submit", "--project", "plangraph", "--file"])
        .arg(&submission);
        cmd
    };
    let config_dir = dir.join("plangraph");
    std::fs::create_dir(&config_dir).unwrap();
    let config = config_dir.join("og-memory-writer.env");
    std::fs::write(&config, "invalid config\n").unwrap();
    let process_settings = [
        submit()
            .env_remove("HOME")
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .unwrap(),
        submit().env("XDG_CONFIG_HOME", dir).output().unwrap(),
    ];
    std::fs::write(
        &config,
        format!(
            "\u{feff}OG_MEMORY_WRITER_BASE_URL=http://127.0.0.1:1/graphs/plangraph-writers\n\
             OG_MEMORY_WRITER_TOKEN_FILE={}\nOG_MEMORY_WRITER_PRIVATE_TERMS_FILE={}\n",
            token_path.display(),
            policy.path().display()
        ),
    )
    .unwrap();
    let bom_config = submit()
        .env("XDG_CONFIG_HOME", dir)
        .env_remove("OG_MEMORY_WRITER_BASE_URL")
        .env_remove("OG_MEMORY_WRITER_TOKEN_FILE")
        .env_remove("OG_MEMORY_WRITER_PRIVATE_TERMS_FILE")
        .output()
        .unwrap();
    for output in process_settings.into_iter().chain([bom_config]) {
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert_eq!(
            output.stdout,
            b"{\"verified\":0,\"blocked\":[[1,\"Refused(Private)\"]]}\n"
        );
    }
}

/// A fixture server grants the writer credential only to the public graph route.
#[cfg(unix)]
#[test]
fn writer_credential_reads_public_graph_and_is_refused_on_private_graph() {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        os::unix::fs::OpenOptionsExt,
        time::{Duration, Instant},
    };
    let fixture = tempfile::tempdir().unwrap();
    let dir = fixture.path();
    let token_path = dir.join("token");
    let credential = format!("fixture-{}", std::process::id());
    let mut token = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&token_path)
        .unwrap();
    writeln!(token, "{credential}").unwrap();
    let terms = tempfile::NamedTempFile::new_in(dir).unwrap();
    std::fs::write(terms.path(), "fictional-workspace\n").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "waiting for private probe");
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("fixture accept: {e}"),
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut auth = false;
            let mut length = 0;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                    break;
                }
                let header = header.to_ascii_lowercase();
                auth |= header == format!("authorization: bearer {credential}\r\n");
                if let Some(value) = header.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            let private = request.starts_with("POST /graphs/plangraph/query ");
            let (status, body) = if request.starts_with("GET /healthz ") {
                assert!(!auth);
                ("200 OK", r#"{"status":"ok"}"#)
            } else if private {
                assert!(auth);
                ("403 Forbidden", "{}")
            } else {
                assert!(auth && request.starts_with("POST /graphs/plangraph-writers/query "));
                (
                    "200 OK",
                    r#"{"graph_commit_id":"writer-pin","row_count":0,"rows":[]}"#,
                )
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            if private {
                break;
            }
        }
    });
    let shared = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_og-memory"));
        cmd.env("XDG_CONFIG_HOME", dir)
            .env(
                "OG_MEMORY_WRITER_BASE_URL",
                format!("{origin}/graphs/plangraph-writers"),
            )
            .env("OG_MEMORY_WRITER_TOKEN_FILE", &token_path)
            .env("OG_MEMORY_WRITER_PRIVATE_TERMS_FILE", terms.path())
            .env("OG_MEMORY_BASE_URL", format!("{origin}/graphs/plangraph"))
            .env("OG_MEMORY_TOKEN_FILE", &token_path);
        cmd
    };
    let writer = shared()
        .args(["brief", "--project", "global"])
        .output()
        .unwrap();
    let private = shared().arg("probe-access").output().unwrap();
    server.join().unwrap();
    assert!(writer.status.success());
    assert!(String::from_utf8(writer.stdout)
        .unwrap()
        .contains("global@writer-pin"));
    assert_eq!(private.status.code(), Some(1));
    assert_eq!(private.stderr, b"Forbidden\n");
}
/// Missing config directories still produce the writer-specific provisioning error.
#[test]
fn writer_brief_names_the_missing_transport_without_a_home() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_og-memory"))
        .env_clear()
        .args(["brief", "--project", "plangraph"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stderr, b"WriterHttpUnconfigured\n");
}
