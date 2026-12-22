use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::Duration;

#[cfg(unix)]
#[path = "keeper_events/close_local.rs"]
mod close_local;
#[cfg(unix)]
#[path = "keeper_events/contract.rs"]
mod contract;
#[cfg(unix)]
#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[cfg(unix)]
#[path = "../src/keeper_policy/refresh_preview/daemon_tests/message_http.rs"]
mod message_http;
#[cfg(unix)]
#[path = "keeper_events/messages_wait.rs"]
mod messages_wait;
#[cfg(unix)]
#[path = "keeper_events/postgres_regressions.rs"]
mod postgres_regressions;
#[cfg(unix)]
#[path = "../../test_support/python.rs"]
mod test_python;
#[cfg(unix)]
#[path = "keeper_events/token_integrity.rs"]
mod token_integrity;
#[cfg(unix)]
use serde_json::{json, Value};

/// Check that the admin entry point loads the storage layer and validates configuration.
#[cfg(unix)]
#[test]
fn keeper_admin_reaches_configuration_validation() {
    let admin = test_python::command()
        .env_remove("PG_CONFIG")
        .args(["-m", "plangraph.keeper.cli", "admin", "verify"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&admin.stderr);
    assert_eq!(admin.status.code(), Some(2), "{stderr}");
    assert_eq!(stderr.trim(), "admin needs --config or PG_CONFIG");
}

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
    let mutations = json!([
        ["payload", "{\"modified\":true}", 1],
        ["prev_hash", "deadbeef", 2]
    ]);
    let Some(results) = postgres_verification(fixture, mutations) else {
        return;
    };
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

#[cfg(unix)]
#[test]
fn keeper_verifies_evidence_against_events_on_postgres() {
    let fixture = r#"
import json, os, sys
from contextlib import closing
import psycopg
from psycopg import sql
from plangraph.keeper.auth import Principal, add_principal
from plangraph.keeper.db import open_db
from plangraph.keeper.events import verify_integrity
from plangraph.keeper.evidence_types import Result
from plangraph.keeper.store import Store

class VerifiedDecision:
    def verify(self, item, ref, context):
        return Result(True, 'verified', ref)

with closing(open_db(sys.argv[1], create=True)) as conn:
    schema = sql.Identifier(conn.schema)
    try:
        router = Principal('router', 'router', [])
        writer = Principal('writer', 'l1', ['demo'])
        for principal in (router, writer):
            add_principal(conn, principal.name, principal.role, principal.projects)
        store = Store(conn, verifiers={'decision': VerifiedDecision()})
        store.create_items(router, [
            dict(project='demo', id='A', title='Work', kind='lane', done_criteria='checked', evidence_kinds=['any']),
            dict(project='demo', id='G', title='Goal', kind='goal', depends_on=['demo:A']),
        ])
        epoch = store.claim(writer, 'demo:A')['epoch']
        store.add_evidence(writer, 'demo:A', epoch, 'decision', {'id': 'D-1'})
        store.submit(writer, 'demo:A', epoch)
        results = [verify_integrity(conn)]
        for statement in json.loads(sys.argv[2]):
            conn.execute('BEGIN IMMEDIATE')
            try:
                conn.execute(statement)
                results.append(verify_integrity(conn))
            finally:
                conn.rollback()
        results.append(verify_integrity(conn))
        print(json.dumps(results))
    finally:
        conn.close()
        with psycopg.connect(os.environ['PG_DSN'], autocommit=True) as admin:
            admin.execute(sql.SQL('DROP SCHEMA {} CASCADE').format(schema))
"#;
    let mutations = json!([
        "UPDATE evidence SET kind='run-record' WHERE key='demo:A'",
        "UPDATE evidence SET epoch=epoch+7 WHERE key='demo:A'",
        "INSERT INTO evidence(key,epoch,kind,ref,verified) VALUES('demo:A',NULL,'decision','{}',0)",
        "UPDATE evidence SET verified=0 WHERE key='demo:A'"
    ]);
    let Some(results) = postgres_verification(fixture, mutations) else {
        return;
    };
    let [clean, kind, epoch, null_epoch, verified, restored] = results.as_slice() else {
        panic!("unexpected evidence verification results: {results:?}");
    };
    assert!(clean.is_empty(), "{clean:?}");
    for mismatch in [kind, epoch] {
        assert_eq!(mismatch.len(), 1, "{mismatch:?}");
        assert_eq!(mismatch[0]["key"], "demo:A");
        assert_eq!(mismatch[0]["field"], "evidence_shape");
    }
    assert!(!null_epoch.is_empty() && null_epoch.iter().all(|entry| entry["field"] == "evidence"));
    assert!(verified
        .iter()
        .any(|entry| entry["code"] == "evidence_mismatch" && entry["key"] == "demo:A"));
    assert!(restored.is_empty(), "{restored:?}");
}

/// Run verification against a disposable keeper and decode the observations.
#[cfg(unix)]
fn postgres_verification(fixture: &str, mutations: Value) -> Option<Vec<Vec<Value>>> {
    let temp = tempfile::tempdir().unwrap();
    let mut python = keeper_postgres::command()?;
    let output = python
        .arg(fixture)
        .arg(temp.path().join("keeper.db"))
        .arg(mutations.to_string())
        .output()
        .unwrap();
    if output.status.code() == Some(77) {
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        return None;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(serde_json::from_slice(&output.stdout).unwrap())
}
