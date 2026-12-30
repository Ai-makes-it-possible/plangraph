use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Output},
    time::{Duration, Instant},
};

/// A successful exit alone gives no proof that the Windows verifier ran.
#[test]
fn powershell_go_gate_requires_interpreter_output() {
    let gate = include_str!("../../../deploy/omniroute/lib/invoke-go-gate.ps1");
    assert!(gate.contains("Get-Command plangraph -CommandType Application"));
    assert!(gate.contains("$outLines.Count -ne 1 -or $outLines[0] -cne $expected"));
}

/// Build a verifier invocation isolated from the host's source and profile.
fn command(root: &Path, reference: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    cmd.args(["omniroute-go", "verify-ref", "--ref", reference, "--root"])
        .arg(root)
        .env("HOME", root)
        .env("PLANGRAPH_ENV_FILE", root.join("fixture.env"))
        .env_remove("PLANGRAPH_SITE_CONFIG")
        .env_remove("PG_URL")
        .env_remove("PG_TOKEN_FILE")
        .env_remove("AUTOOS_DECISIONS_LOG")
        .env_remove("AUTOOS_WORKERS_DIR")
        .env("AUTOOS_ROUTING_DIR", root);
    cmd
}

/// Run the verification in the fixture environment.
fn verify(root: &Path, reference: &str, offline: bool) -> Output {
    let mut cmd = command(root, reference);
    if offline {
        cmd.arg("--offline");
    }
    cmd.output().unwrap()
}

#[test]
fn run_references_must_be_single_safe_path_components() {
    let dir = tempfile::tempdir().unwrap();
    for reference in [
        "20261216-123456-other/record",
        "20261216-123456-other\\record",
        "D-44\n",
    ] {
        for offline in [false, true] {
            let output = verify(dir.path(), reference, offline);
            assert_eq!(output.status.code(), Some(2), "{reference}");
            assert!(output.stdout.is_empty());
        }
    }
}

#[test]
fn later_verified_decision_survives_an_unreadable_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("docs")).unwrap();
    fs::write(
        root.join("docs/decisions-log.md"),
        "~~~\n| D-42 | example |\n",
    )
    .unwrap();
    fs::write(root.join("DECISIONS.md"), "| D-43 | demo | approved |\n").unwrap();
    let verified = verify(root, "D-43", false);
    assert!(verified.status.success(), "{verified:?}");
    assert_eq!(
        String::from_utf8_lossy(&verified.stdout).trim(),
        "GO-VERIFIED"
    );
    let refused = verify(root, "D-42", false);
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("unclosed code fence"));
}

#[test]
fn proof_requires_an_exact_artefact_or_explicit_offline_choice() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("DECISIONS.md"), "## D-420 and D-7\n").unwrap();
    fs::write(root.join("QUESTIONS.md"), "- OS-99\n").unwrap();
    fs::create_dir_all(root.join("logs/workers")).unwrap();
    fs::write(root.join("logs/workers/20261216-123456-judge.json"), "{}").unwrap();
    fs::create_dir_all(root.join("logs/agents/20261216-123456-other")).unwrap();
    for reference in [
        "D-7",
        "OS-99",
        "20261216-123456-judge",
        "20261216-123456-other",
    ] {
        let output = verify(root, reference, false);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"GO-VERIFIED\n");
    }
    let missing = verify(root, "D-42", false);
    assert_eq!(missing.status.code(), Some(2));
    assert!(missing.stdout.is_empty());
    let offline = verify(root, "D-42", true);
    assert!(offline.status.success());
    assert_eq!(offline.stdout, b"GO-OFFLINE: D-42 unverified\n");
}

/// A matching legacy log cannot satisfy OmniRoute when the configured Keeper is unavailable.
#[test]
fn a_log_override_cannot_satisfy_the_selected_keeper_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let log = root.join("DECISIONS.md");
    let site = root.join("site.toml");
    let token = root.join("token");
    fs::write(&log, "| D-42 | demo | Go ahead. | operator | |\n").unwrap();
    fs::write(&site, "[keeper]\ndecision_source = \"keeper\"\n").unwrap();
    fs::write(&token, "fixture-token").unwrap();
    let output = command(root, "D-42")
        .env("AUTOOS_DECISIONS_LOG", log)
        .env("PLANGRAPH_SITE_CONFIG", site)
        .env("PG_URL", "http://127.0.0.1:0")
        .env("PG_TOKEN_FILE", token)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Keeper decision source"));
}

/// The verifier requires the Keeper proof even when a matching document row claims authority.
#[test]
fn keeper_decision_requires_an_active_router_proof() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let site = root.join("site.toml");
    let token = root.join("token");
    fs::write(&site, "[keeper]\ndecision_source = \"keeper\"\n").unwrap();
    fs::write(&token, "fixture-token").unwrap();

    for proof in [false, true] {
        let server = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        server.set_nonblocking(true).unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let child = command(root, "D-42")
            .env("PLANGRAPH_SITE_CONFIG", &site)
            .env("PG_URL", url)
            .env("PG_TOKEN_FILE", &token)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match server.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        let mut child = child;
                        let _ = child.kill();
                        panic!(
                            "no Keeper proof request: {:?}",
                            child.wait_with_output().unwrap()
                        );
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = String::new();
        let mut reader = BufReader::new(&stream);
        reader.read_line(&mut request).unwrap();
        let mut headers = String::new();
        loop {
            let start = headers.len();
            assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
            if &headers[start..] == "\r\n" {
                break;
            }
        }
        assert!(headers
            .lines()
            .any(|line| line.eq_ignore_ascii_case("authorization: Bearer fixture-token")));
        let body = serde_json::json!({
            "source":"keeper", "withheld":0, "partial":false, "router_decision":proof,
            "document":"| D-42 | demo | Go ahead. | operator | |\n",
        })
        .to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(
            request,
            "GET /v1/decision_document?router_decision=D-42 HTTP/1.1\r\n"
        );
        if proof {
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, b"GO-VERIFIED\n");
        } else {
            assert_eq!(output.status.code(), Some(2), "{output:?}");
            assert!(output.stdout.is_empty());
            assert!(String::from_utf8_lossy(&output.stderr)
                .contains("Keeper has no active router or protected-log decision D-42"));
        }
    }
}
