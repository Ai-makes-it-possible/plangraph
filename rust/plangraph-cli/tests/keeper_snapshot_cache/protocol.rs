//! Verify the authenticated snapshot HTTP route and timing contract.
use super::{
    fixture::{http, run, Fixture},
    priority,
};
use pyo3::prelude::*;
use serde_json::json;
use std::{
    thread,
    time::{Duration, Instant},
};

case!(
    /// Exercise S1 through authenticated HTTP and retain legacy JSON number behavior.
    keeper_snapshot_cache_serves_s1_projections,
    |f| {
        f.start(30.0);
        f.seed(false);
        let snapshot = f.get("snapshot", "reader");
        assert_eq!(snapshot.status, 200);
        assert_eq!(f.get("snapshot?open=&fmt=", "reader").body, snapshot.body);
        for (query, parameter) in [
            ("open=1&open=private", "open"),
            ("open=1&closed=1", "open closed"),
            ("fields=title&fmt=text", "fmt"),
            ("since=invalid", "since"),
            ("blocks=private", "blocks"),
        ] {
            let reply = f.get(&format!("snapshot?{query}"), "reader");
            assert_eq!(reply.status, 400);
            assert_eq!(reply.json()["msg"], parameter);
        }
        let text = f.get("snapshot?fmt=text", "reader");
        assert!(text.mime.starts_with("text/plain"));
        assert_eq!(text.body, f.get("snapshot?fmt=text", "reader").body);
        let filtered = f.get(
            "snapshot?open=1&fields=title,merged_on_default&blocks=items,aliases,progress",
            "reader",
        );
        assert_eq!(filtered.status, 200);
        let shape = filtered.json();
        assert_eq!(shape["filter"]["returned"], 2);
        assert_eq!(shape["progress"], snapshot.json()["progress"]);
        assert_eq!(shape["aliases"], snapshot.json()["aliases"]);
        assert!(shape["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["merged_on_default"] == false && row["key"].is_string()));
        assert_eq!(
            f.get("snapshot?closed=1", "reader").json()["filter"]["total"],
            0
        );
        let boundary = snapshot.json()["activity"].as_array().unwrap()[0]["ts"]
            .as_str()
            .unwrap()
            .to_owned();
        let since = f
            .get(
                &format!("snapshot?since={boundary}&blocks=activity"),
                "reader",
            )
            .json();
        assert_eq!(since["activity"][0]["ts"], boundary);
        let after = f
            .get(
                "snapshot?since=2099-01-01T00:00:00Z&blocks=activity",
                "reader",
            )
            .json();
        assert_eq!(after["activity"], json!([]));
        assert_eq!(f.probes.captures.count(), 2);
        let uncached = f.uncached(
            "snapshot",
            json!({"open":1,"fields":"title,merged_on_default","blocks":"items,aliases,progress"}),
        );
        assert_eq!(
            shape,
            serde_json::from_slice::<serde_json::Value>(&uncached).unwrap()
        );

        let route = "snapshot?open=1&fields=title";
        let selected = f.probes.selected.count();
        let initial = f.get(route, "reader");
        assert_eq!(initial.status, 200);
        assert_eq!(initial.body, f.get(route, "reader").body);
        assert_eq!(f.probes.selected.count() - selected, 2);
        for second in 0..64 {
            let (minute, second) = (second / 60, second % 60);
            assert_eq!(
                f.get(
                    &format!("snapshot?since=2020-01-01T00:{minute:02}:{second:02}Z"),
                    "reader"
                )
                .status,
                200
            );
        }
        let selected = f.probes.selected.count();
        assert_eq!(f.get("snapshot?open=1&fields=title", "reader").status, 200);
        assert_eq!(
            f.probes.selected.count() - selected,
            2,
            "old view was not evicted"
        );
        let previous = f.get("snapshot?fields=estimate_h", "reader").json();
        f.sql("UPDATE items SET estimate_h='NaN' WHERE key='demo:TASK'");
        priority(f, 8);
        let raw = f.get("snapshot", "reader");
        assert_eq!(raw.status, 200);
        assert!(String::from_utf8_lossy(&raw.body).contains("NaN"));
        let projected = f.get("snapshot?fields=estimate_h", "reader");
        assert_eq!(projected.status, 200);
        assert!(String::from_utf8_lossy(&projected.body).contains("NaN"));
        let head = format!(
            "\"head_seq\": {}",
            previous["head_seq"].as_u64().unwrap() + 1
        );
        assert!(String::from_utf8_lossy(&projected.body).contains(&head));
        f.publish().unwrap();
        f.verify().unwrap();
    }
);

case!(
    /// Use durable run/oversight credentials against a warmed generation.
    keeper_snapshot_cache_checks_permissions_on_hits,
    |f| {
        f.start(30.0);
        f.seed(false);
        let warm = f.get("snapshot", "reader");
        assert_eq!(warm.status, 200);
        let run_token = "fixture-run";
        let hash = bearer_hash(run_token);
        f.sql(&format!("INSERT INTO run_tokens(id,token_sha256,key,project,epoch,role,run_id,created_at,expires_at) VALUES (1,'{hash}','demo:TASK','demo',0,'writer','fixture','2020-01-01T00:00:00Z','2099-01-01T00:00:00Z')"));
        let denied = http(&f.endpoint, "snapshot", run_token);
        assert_eq!(denied.status, 403);
        assert!(denied.json().get("items").is_none());
        let oversight = oversight(f, "active", "2099-01-01T00:00:00Z", 1);
        let text = http(&f.endpoint, "snapshot?fmt=text", &oversight);
        assert_eq!(text.status, 200);
        assert_eq!(text.mime, "text/plain; charset=utf-8");
        assert_eq!(text.body, f.get("snapshot?fmt=text", "reader").body);
        let failure = "keeper: request failed: ConnectionLost";
        let failures = f
            .journal
            .text()
            .lines()
            .filter(|line| *line == failure)
            .count();
        f.probes
            .heads
            .fail("plangraph.keeper.errors", "ConnectionLost");
        assert_eq!(http(&f.endpoint, "snapshot", &oversight).status, 503);
        assert_eq!(
            f.journal
                .text()
                .lines()
                .filter(|line| *line == failure)
                .count(),
            failures + 1
        );
        assert_eq!(f.get("snapshot", "reader").body, warm.body);
        let expired = oversight_token(f, "expired", "2000-01-01T00:00:00Z", 2);
        let old = http(&f.endpoint, "snapshot", &expired);
        assert_eq!(old.status, 401);
        assert_eq!(old.json()["error"], "forbidden");
        let count =
            f.db.query_one(
                "SELECT COUNT(*) FROM oversight_ops WHERE token_id=2 AND outcome='denied'",
                &[],
            )
            .unwrap();
        assert_eq!(count.get::<_, i64>(0), 1);
        f.sql("UPDATE principals SET active=0 WHERE name='reader'");
        assert_eq!(f.get("snapshot", "reader").status, 401);
        assert_eq!(f.probes.captures.count(), 2);
    }
);

case!(
    /// Check timings after terminal records, including oversight holds and a follower deadline.
    keeper_snapshot_cache_reports_per_call_cost,
    |f| {
        f.start(30.0);
        Python::attach(super::hooks::require_unlocked_response).unwrap();
        f.seed(false);
        let cold = f.get("snapshot", "reader");
        f.journal.records("snapshot_serve_timing", 1);
        let hot = f.get("snapshot", "reader");
        f.journal.records("snapshot_serve_timing", 2);
        assert_eq!(cold.body, hot.body);
        let filtered = f.get("snapshot?open=1", "reader");
        f.journal.records("snapshot_serve_timing", 3);
        assert_eq!(filtered.status, 200);
        let invalid = f.get("snapshot?open=private", "reader");
        f.journal.records("snapshot_serve_timing", 4);
        assert_eq!(invalid.status, 400);

        let token = oversight(f, "active", "2099-01-01T00:00:00Z", 1);
        let gate = f.probes.auth.pause();
        let url = f.endpoint.clone();
        let client = thread::spawn(move || http(&url, "snapshot", &token));
        gate.reached();
        let start = Instant::now();
        thread::sleep(Duration::from_millis(30));
        drop(gate);
        let held = client.join().unwrap();
        assert_eq!(held.status, 200);
        assert!(start.elapsed() >= Duration::from_millis(30));

        priority(f, 8);
        let gate = f.probes.captures.pause();
        let url = f.endpoint.clone();
        let token = f.token("reader");
        let client = thread::spawn(move || http(&url, "snapshot", &token));
        gate.reached();
        assert_eq!(f.get("snapshot", "reader").status, 503);
        drop(gate);
        let latest = client.join().unwrap();
        assert_eq!(latest.status, 200);
        f.publish().unwrap();
        let records = f.journal.records("snapshot_serve_timing", 7);
        assert_eq!(records.len(), 7);
        assert!(records[1].contains("cache=hit") && records[1].contains("build_ms=0 encode_ms=0"));
        assert_eq!(ms(&records[0], "hold_ms"), 0);
        assert!(ms(&records[4], "hold_ms") >= 20);
        assert!(ms(&records[4], "serve_ms") >= ms(&records[4], "hold_ms"));
        let timeout = records
            .iter()
            .find(|line| line.contains("outcome=unavailable"))
            .unwrap();
        // The refusal comes after the full wait and before the CLI's 15 s request timeout.
        assert!((11_900..15_000).contains(&ms(timeout, "serve_ms")) && ms(timeout, "hold_ms") == 0);
        assert!(!records.iter().any(|line| line.contains("private")));
        for (row, bytes) in records.iter().zip([
            cold.body.len(),
            hot.body.len(),
            filtered.body.len(),
            invalid.body.len(),
            held.body.len(),
        ]) {
            assert_eq!(ms(row, "bytes"), bytes as u64);
        }
        assert_eq!(f.journal.records("snapshot_file_timing", 2).len(), 2);
        assert_failed_body_timing(f, latest.body.len());
        assert_bad_target(f);
    }
);

/// Count the attempted byte length even though the socket never delivered the entity.
fn assert_failed_body_timing(f: &Fixture, bytes: usize) {
    use std::io::{Read, Write};
    Python::attach(super::hooks::time_out_snapshot_body).unwrap();
    let mut socket =
        std::net::TcpStream::connect(f.endpoint.trim_start_matches("http://")).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(socket, "GET /v1/snapshot?body-timeout=1 HTTP/1.1\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n", f.token("reader")).unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(headers.lines().next().unwrap().contains(" 200 "));
    assert!(body.is_empty());
    let records = f.journal.records("snapshot_serve_timing", 8);
    assert!(records[7].contains("outcome=error"));
    assert_eq!(ms(&records[7], "bytes"), bytes as u64);
}

/// Hash only the generated fixture credential through Keeper's own auth function.
fn bearer_hash(token: &str) -> String {
    Python::attach(|py| {
        py.import("plangraph.keeper.auth")
            .unwrap()
            .call_method1("hash_token", (token,))
            .unwrap()
            .extract()
            .unwrap()
    })
}

/// Create a scoped principal before adding a test token.
fn oversight(f: &mut Fixture, name: &str, expires: &str, id: u8) -> String {
    Python::attach(|py| {
        let conn = f.world.bind(py).getattr("conn").unwrap();
        py.import("plangraph.keeper.auth")
            .unwrap()
            .call_method1("add_oversight_principal", (conn, "overseer", ["demo"]))
            .unwrap();
    });
    oversight_token(f, name, expires, id)
}

/// Install a durable scoped token with the requested expiration in the private schema.
fn oversight_token(f: &mut Fixture, name: &str, expires: &str, id: u8) -> String {
    let prefix: String = Python::attach(|py| {
        py.import("plangraph.keeper.auth")
            .unwrap()
            .getattr("OVERSIGHT_PREFIX")
            .unwrap()
            .extract()
            .unwrap()
    });
    let token = format!("{prefix}{name}");
    let hash = bearer_hash(&token);
    f.sql(&format!("INSERT INTO oversight_tokens(id,token_sha256,principal,generation,created_at,expires_at) VALUES ({id},'{hash}','overseer',{id},'1990-01-01T00:00:00Z','{expires}')"));
    token
}

/// Parse fixed numeric fields without accessing request payloads.
fn ms(row: &str, label: &str) -> u64 {
    row.split_whitespace()
        .find_map(|field| field.split_once('=').filter(|(key, _)| *key == label))
        .unwrap()
        .1
        .parse()
        .unwrap()
}

/// Send a malformed absolute-form target and preserve the original request error handler.
fn assert_bad_target(f: &Fixture) {
    use std::io::{BufRead, BufReader, Write};
    let mut socket =
        std::net::TcpStream::connect(f.endpoint.trim_start_matches("http://")).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
        .write_all(b"GET http://[x]/v1/snapshot HTTP/1.1\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut line = String::new();
    BufReader::new(socket).read_line(&mut line).unwrap();
    assert!(line.contains(" 500 "), "{line}");
    assert!(!f.journal.text().contains("http://[x]"));
}
