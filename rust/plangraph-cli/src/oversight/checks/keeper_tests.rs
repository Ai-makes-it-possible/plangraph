use super::keeper::{health, schema_version};
use crate::oversight::finding::Severity;

#[test]
fn invalid_json_from_keeper_fires() {
    let (signals, _) = health(Ok(b"not-json".to_vec()), 0, 2, schema_version().unwrap()).unwrap();
    assert_eq!(signals[0].subject, "invalid-json");
    assert_eq!(signals[0].severity, Severity::Urgent);
}

#[test]
fn schema_mismatch_fires() {
    let expected = schema_version().unwrap();
    let body = serde_json::json!({"status":"ok","schema_version":expected + 1}).to_string();
    let (signals, _) = health(Ok(body.into_bytes()), 0, 2, expected).unwrap();
    assert_eq!(signals[0].subject, "schema-mismatch");
}

#[test]
fn keeper_down_still_writes_the_finding() {
    use crate::oversight::inbox::{Reading, Store};

    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let expected = schema_version().unwrap();
    let (signals, streak) = health(Err("offline".into()), 0, 2, expected).unwrap();
    assert!(signals.is_empty());
    let (signals, _) = health(Err("offline".into()), streak, 2, expected).unwrap();
    store
        .edit(|inbox| {
            inbox.observe(
                &Reading {
                    host: "fixture",
                    check: "keeper.health",
                    probe: None,
                    dedup: "keeper.health:<host>:<subject>",
                    to: &["overseer".into()],
                    now: 10_000,
                    period: 120,
                    clear_after: 3,
                },
                signals,
            );
            Ok(())
        })
        .unwrap();
    let inbox = store.read().unwrap();
    assert_eq!(inbox.list("overseer", 10_000)[0].severity, Severity::Urgent);
}

#[test]
fn missing_applied_schema_version_is_blind() {
    let expected = schema_version().unwrap();
    for body in [
        serde_json::json!({"status":"ok"}),
        serde_json::json!({"status":"ok","schema_version":null}),
        serde_json::json!({"status":"ok","schema_version":0}),
    ] {
        let reply = Ok(serde_json::to_vec(&body).unwrap());
        assert_eq!(
            health(reply, 0, 2, expected).unwrap_err(),
            "keeper health omits its applied schema version"
        );
    }
}
