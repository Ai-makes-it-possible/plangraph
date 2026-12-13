use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::Duration;

#[cfg(unix)]
#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[cfg(unix)]
#[path = "../../test_support/python.rs"]
mod test_python;

#[test]
fn keeper_events_reads_a_page_using_the_principal_token() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline, "no keeper request");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("{e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let lines: Vec<_> = BufReader::new(&stream)
            .lines()
            .map(Result::unwrap)
            .take_while(|line| !line.is_empty())
            .collect();
        assert_eq!(lines[0], "GET /v1/events?since=7&limit=10 HTTP/1.1");
        assert!(lines
            .iter()
            .any(|line| line.eq_ignore_ascii_case("Authorization: Bearer fixture-token")));
        let body = r#"{"rows":[],"next_cursor":7,"more":false}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token");
    std::fs::write(&token, "fixture-token\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .env("PLANGRAPH_ENV_FILE", dir.path().join("env"))
        .env("PG_URL", format!("http://{address}"))
        .env("PG_TOKEN_FILE", token)
        .args(["keeper", "events", "--since", "7", "--limit", "10"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    server.join().unwrap();
    let page: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(page["next_cursor"], 7);
}

#[cfg(unix)]
#[test]
fn keeper_verifies_payload_and_previous_hash_on_postgres() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = r#"
import json, os, sys
from contextlib import closing
import psycopg
from psycopg import sql
from plangraph.keeper.db import open_db
from plangraph.keeper.events import append_event, verify_chain

with closing(open_db(sys.argv[1], create=True)) as conn:
    schema = sql.Identifier(conn.schema)
    try:
        conn.execute('BEGIN IMMEDIATE')
        for key in ('demo:A', 'demo:B'):
            append_event(conn, '2026-01-01T00:00:00Z', 'router', 'router', None, key, 'item_created', {})
        conn.commit()
        results = [verify_chain(conn)]
        with psycopg.connect(os.environ['PG_DSN'], autocommit=True) as admin:
            admin.execute(sql.SQL('SET search_path TO {}').format(schema))
            for column, value, seq in json.loads(sys.argv[2]):
                admin.execute('ALTER TABLE events DISABLE TRIGGER trg_events_append_only_update')
                field = sql.Identifier(column)
                read = sql.SQL('SELECT {} FROM events WHERE seq = %s').format(field)
                statement = sql.SQL('UPDATE events SET {} = %s WHERE seq = %s').format(field)
                original = admin.execute(read, (seq,)).fetchone()[0]
                admin.execute(statement, (value, seq))
                results.append(verify_chain(conn))
                admin.execute(statement, (original, seq))
                admin.execute('ALTER TABLE events ENABLE TRIGGER trg_events_append_only_update')
        results.append(verify_chain(conn))
        print(json.dumps(results))
    finally:
        with psycopg.connect(os.environ['PG_DSN'], autocommit=True) as admin:
            admin.execute(sql.SQL('DROP SCHEMA {} CASCADE').format(schema))
"#;
    let mutations = serde_json::json!([
        ["payload", "{\"modified\":true}", 1],
        ["prev_hash", "deadbeef", 2]
    ]);
    let output = keeper_postgres::command()
        .arg(fixture)
        .arg(temp.path().join("keeper.db"))
        .arg(mutations.to_string())
        .output()
        .unwrap();
    if output.status.code() == Some(77) {
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let results: Vec<Vec<serde_json::Value>> = serde_json::from_slice(&output.stdout).unwrap();
    let [clean, payload, prev_hash, restored] = results.as_slice() else {
        panic!("unexpected event verification results: {results:?}");
    };
    assert!(clean.is_empty());
    assert!(payload
        .iter()
        .any(|problem| problem["code"] == "hash_mismatch" && problem["seq"] == 1));
    assert!(prev_hash
        .iter()
        .any(|problem| problem["code"] == "prev_hash_mismatch" && problem["seq"] == 2));
    assert!(restored.is_empty());
}
