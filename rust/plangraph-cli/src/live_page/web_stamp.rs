//! Keep the successful Keeper read time distinct from the cached snapshot generation time.

use super::web_source;
use crate::ci_watch::keeper;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

#[derive(Deserialize, Serialize)]
struct Observation {
    seq: u64,
    head: Value,
    at: String,
}

/// Verify the snapshot head directly because the renderer can serve a local fallback.
pub(super) fn plan_bytes(
    plan: &str,
    state: &Path,
    env: &BTreeMap<String, String>,
    log: impl FnOnce(&str),
) -> Vec<u8> {
    let observation = keeper::http(env)
        .and_then(|http| http.snapshot_head())
        .inspect_err(|reason| {
            log(&format!("live-page: Keeper read check failed: {reason}"));
        });
    stamped(plan, state, observation, || chrono::Utc::now().to_rfc3339())
        .unwrap_or_else(|| plan.as_bytes().to_vec())
}

/// Advance only on a matching live answer and persist across failed reads and release switches.
fn stamped(
    plan: &str,
    state: &Path,
    observation: Result<Value, String>,
    clock: impl FnOnce() -> String,
) -> Option<Vec<u8>> {
    let mut data: Value = serde_json::from_str(plan).ok()?;
    let seq = data["head_seq"].as_u64()?;
    let head = data.get("head")?.clone();
    let previous = web_source::file(state, "Keeper read stamp")
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<Observation>(&bytes).ok())
        .filter(|prior| prior.seq == seq && prior.head == head);
    let matching = observation.is_ok_and(|live| {
        live["head_seq"].as_u64() == Some(seq) && live.get("head") == Some(&head)
    });
    let latest = if matching {
        let fresh = Observation {
            seq,
            head,
            at: clock(),
        };
        let bytes = serde_json::to_vec(&fresh).ok()?;
        if let Err(error) = crate::atomic::write(state, &bytes) {
            eprintln!(
                "live-page: cannot record Keeper read time ({})",
                error.kind()
            );
        }
        fresh
    } else {
        previous?
    };
    data["keeper_read_at"] = Value::String(latest.at);
    serde_json::to_vec(&data).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PLAN: &str =
        r#"{"items":[],"head_seq":43899,"head":"same","generated":"2026-12-25T04:42:11Z"}"#;

    /// Missing credentials produce exactly one publisher diagnostic and no invented timestamp.
    #[test]
    fn missing_keeper_token_logs_once_and_leaves_freshness_unknown() {
        let root = tempfile::tempdir().unwrap();
        let env = BTreeMap::from([("PG_URL".into(), "http://127.0.0.1:1".into())]);
        let mut messages = Vec::new();
        let plan = plan_bytes(PLAN, &root.path().join("stamp.json"), &env, |line| {
            messages.push(line.to_owned());
        });
        assert_eq!(
            messages,
            ["live-page: Keeper read check failed: PG_TOKEN_FILE required"]
        );
        assert!(serde_json::from_slice::<Value>(&plan)
            .unwrap()
            .get("keeper_read_at")
            .is_none());
    }

    /// Exercise the authenticated snapshot endpoint through the real publisher.
    #[test]
    fn keeper_snapshot_request_checks_the_wire_contract_and_logs_refusal_once() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::time::Duration;

        let root = tempfile::tempdir().unwrap();
        let token = root.path().join("token");
        std::fs::write(&token, "fixture-token\n").unwrap();
        for (index, (status, body, expected)) in [
            ("200 OK", r#"{"head_seq":43899,"head":"same"}"#, None),
            (
                "403 Forbidden",
                r#"{"detail":"denied"}"#,
                Some("Keeper snapshot unavailable"),
            ),
            (
                "200 OK",
                r#"{"seq":43899,"revision":"same"}"#,
                Some("Keeper snapshot has no head"),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let env = BTreeMap::from([
                (
                    "PG_URL".into(),
                    format!("http://{}/", listener.local_addr().unwrap()),
                ),
                ("PG_TOKEN_FILE".into(), token.display().to_string()),
            ]);
            let stub = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                for line in BufReader::new(&stream).lines() {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    request.push(line);
                }
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                request
            });
            let mut messages = Vec::new();
            let plan = plan_bytes(PLAN, &root.path().join(index.to_string()), &env, |line| {
                messages.push(line.to_owned())
            });
            let plan: Value = serde_json::from_slice(&plan).unwrap();
            assert_eq!(
                plan.get("keeper_read_at").is_some(),
                expected.is_none(),
                "{status}: {messages:?}"
            );
            assert_eq!(
                messages,
                expected
                    .map(|reason| format!("live-page: Keeper read check failed: {reason}"))
                    .into_iter()
                    .collect::<Vec<_>>()
            );
            let request = stub.join().unwrap();
            assert_eq!(
                request[0],
                "GET /v1/snapshot?fmt=json&blocks=aliases&fields=key HTTP/1.1"
            );
            assert!(
                request
                    .iter()
                    .any(|line| line.eq_ignore_ascii_case("Authorization: Bearer fixture-token")),
                "{request:?}"
            );
        }
    }

    #[test]
    fn keeper_stamp_survives_a_failed_read_after_an_unchanged_plan_was_read_twice() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("keeper-read.json");
        let plan = PLAN;
        let read = || Ok(json!({"head_seq":43899,"head":"same"}));
        let publish = |at: &str, observation| {
            serde_json::from_slice::<Value>(
                &stamped(plan, &path, observation, || at.to_owned()).unwrap(),
            )
            .unwrap()
        };
        let first = publish("2026-12-25T04:52:00Z", read());
        let second = publish("2026-12-25T04:57:00Z", read());
        let failed = publish("2026-12-25T05:23:00Z", Err("Keeper unreadable".into()));
        let other = publish(
            "2026-12-25T05:24:00Z",
            Ok(json!({"head_seq":43900,"head":"other"})),
        );
        assert_eq!(first["keeper_read_at"], "2026-12-25T04:52:00Z");
        assert_eq!(second["keeper_read_at"], "2026-12-25T04:57:00Z");
        assert_eq!(failed, second);
        assert_eq!(other, second);
        assert_eq!(failed["generated"], "2026-12-25T04:42:11Z");
    }
}
