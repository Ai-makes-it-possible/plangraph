#[test]
fn interactive_binary_resolves_transport_from_its_config() {
    let root = std::env::temp_dir().join(format!("og-config-fixture-{}", std::process::id()));
    let dir = root.join("plangraph");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("og-memory.env"),
        format!(
            "OG_MEMORY_BASE_URL=http://127.0.0.1:1/graphs/local\nOG_MEMORY_TOKEN_FILE={}\n",
            dir.join("missing-fixture-token").display()
        ),
    )
    .unwrap();
    let output = binary(&["recall", "--scope", "global"])
        .env("XDG_CONFIG_HOME", &root)
        .output()
        .unwrap();
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(output.stderr, b"HttpConfigurationUnavailable\n");
}

#[test]
fn contract_mismatch_queues_owned_routing_alert() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/graphs/plangraph", listener.local_addr().unwrap());
    let root = std::env::temp_dir().join(format!("og-alert-fixture-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("token");
    let mut token = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    writeln!(token, "fixture-{}", std::process::id()).unwrap();
    let server = thread::spawn(move || {
        for mismatch in [false, true] {
            let (mut stream, headers, _) = receive_request(&listener);
            assert!(headers.starts_with("get /healthz "));
            write_response(&mut stream, "200 OK", r#"{"status":"ok"}"#);
            drop(stream);
            let (mut stream, headers, _) = receive_request(&listener);
            assert!(headers.starts_with("post /graphs/plangraph/query "));
            if mismatch {
                write_response(
                    &mut stream,
                    "400 Bad Request",
                    r#"{"code":"api_contract_mismatch"}"#,
                );
            } else {
                write_response(
                    &mut stream,
                    "200 OK",
                    r#"{"graph_commit_id":"probe","row_count":1,"rows":[{"slug":"plangraph"}]}"#,
                );
            }
        }
    });
    let outbox = root.join("plangraph/watchdog/outbox");
    for mismatch in [false, true] {
        let output = binary(&["probe-access"])
            .env("XDG_STATE_HOME", &root)
            .env("OG_MEMORY_BASE_URL", &base)
            .env("OG_MEMORY_TOKEN_FILE", &path)
            .env("HOST_LINK_ID", "fixture")
            .output()
            .unwrap();
        assert_eq!(output.status.success(), !mismatch);
        let paths: Vec<_> = std::fs::read_dir(&outbox)
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(paths.len(), usize::from(mismatch));
        if mismatch {
            let event: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&paths[0]).unwrap()).unwrap();
            assert_eq!(event["recipient"], "routing");
            assert_eq!(event["item_key"], "plangraph:LE-OMNIGRAPH-CONTRACT-ALERT");
            assert!(event["command"]
                .as_str()
                .unwrap()
                .contains("owner omnigraph-maintainers"));
        }
    }
    server.join().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

/// The timer's snapshot pull reports contract mismatches when its configured reserve is met.
#[test]
fn snapshot_pull_contract_mismatch_queues_owned_routing_alert() {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/graphs/plangraph", listener.local_addr().unwrap());
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("token");
    let mut token = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    writeln!(token, "fixture-token").unwrap();
    let server = thread::spawn(move || {
        let (mut stream, headers, _) = receive_request(&listener);
        assert!(headers.starts_with("post /graphs/plangraph/changes/baseline "));
        write_response(
            &mut stream,
            "400 Bad Request",
            r#"{"code":"api_contract_mismatch"}"#,
        );
    });
    let snapshot_pull = |floor: u64| {
        binary(&["snapshot-pull"])
            .env("XDG_STATE_HOME", root.path())
            .env("OG_MEMORY_BASE_URL", &base)
            .env("OG_MEMORY_TOKEN_FILE", &path)
            .env("OG_MEMORY_SNAPSHOT_MIN_FREE_BYTES", floor.to_string())
            .env("HOST_LINK_ID", "fixture")
            .output()
            .unwrap()
    };
    let output = snapshot_pull(1);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("snapshot-pull failed reason=Unavailable"),
        "{output:?}"
    );
    server.join().unwrap();
    assert!(!output.status.success());
    let mut pending = std::fs::read_dir(root.path().join("plangraph/watchdog/outbox")).unwrap();
    let event: serde_json::Value =
        serde_json::from_slice(&std::fs::read(pending.next().unwrap().unwrap().path()).unwrap())
            .unwrap();
    assert_eq!(event["recipient"], "routing");
    assert_eq!(event["item_key"], "plangraph:LE-OMNIGRAPH-CONTRACT-ALERT");

    let output = snapshot_pull(u64::MAX);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("snapshot-pull failed reason=DiskFloor"),
        "{output:?}"
    );
}

/// Answer a fixture request without retaining response bodies in logs.
fn write_response(stream: &mut TcpStream, status: &str, body: &str) {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}
