//! The one reading of a `pg-spawnd ready` receipt, for the watchdog and host sync.
use crate::hosts::Harness;
use serde_json::Value;

/// The checks a daemon that answered reports.
const CHECKS: [&str; 8] = [
    "binary", "state", "adapter", "claude", "codex", "agy", "opencode", "gateway",
];

/// Whether a check leaves the daemon ready: `ok`, or `not_used` for a harness or the gateway
/// that the computer does not serve.
pub fn passes(name: &str, state: &str) -> bool {
    let unserved = || name == "gateway" || Harness::ALL.iter().any(|one| one.name() == name);
    state == "ok" || (state == "not_used" && unserved())
}

#[derive(Debug, PartialEq)]
pub enum Receipt {
    Ready {
        version: String,
    },
    Unready {
        version: String,
        stale: bool,
        failed: Vec<String>,
    },
    /// No daemon answered.
    Absent,
}

/// Read a complete receipt; anything else is no answer.
pub fn parse(bytes: &[u8]) -> Option<Receipt> {
    let reply: Value = serde_json::from_slice(bytes).ok()?;
    let checks = reply["checks"].as_object()?;
    let status = reply["status"].as_str()?;
    if status == "absent" {
        let named = checks.len() == 1 && reply["checks"]["daemon"] == "absent";
        return named.then_some(Receipt::Absent);
    }
    let complete = CHECKS.iter().all(|name| checks.contains_key(*name));
    if !complete || !checks.values().all(Value::is_string) {
        return None;
    }
    let version = reply["version"].as_str().filter(|v| !v.is_empty())?;
    let failed: Vec<_> = checks
        .iter()
        .filter(|(name, state)| !state.as_str().is_some_and(|state| passes(name, state)))
        .map(|(name, _)| name.clone())
        .collect();
    match (status, failed.is_empty()) {
        ("ready", true) => Some(Receipt::Ready {
            version: version.to_owned(),
        }),
        ("unready", false) => Some(Receipt::Unready {
            version: version.to_owned(),
            stale: reply["checks"]["binary"] == "stale",
            failed,
        }),
        _ => None,
    }
}

/// The process that served a receipt, as the client that read it from the daemon's socket names it.
pub fn served_by(bytes: &[u8]) -> Option<u32> {
    let reply: Value = serde_json::from_slice(bytes).ok()?;
    reply["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
}

/// A check the computer does not serve is no failure; only a harness and the gateway can be one.
#[test]
fn not_used_passes_for_harnesses_and_the_gateway_only() {
    let read = |name: &str| {
        let mut checks: serde_json::Map<_, _> = CHECKS
            .iter()
            .map(|check| ((*check).to_owned(), "ok".into()))
            .collect();
        checks.insert(name.into(), "not_used".into());
        let reply = serde_json::json!({"status": "ready", "version": "v", "checks": checks});
        parse(reply.to_string().as_bytes())
    };
    let ready = Some(Receipt::Ready {
        version: "v".into(),
    });
    for name in ["claude", "codex", "agy", "opencode", "gateway"] {
        assert_eq!(read(name), ready, "{name}");
    }
    for name in ["binary", "state", "adapter"] {
        assert_eq!(read(name), None, "{name}");
    }
}

/// Only a whole process id names a process.
#[test]
fn a_receipt_names_its_serving_process_or_none() {
    assert_eq!(served_by(br#"{"status":"ready","pid":7}"#), Some(7));
    for unnamed in [
        r#"{"status":"ready"}"#,
        r#"{"pid":null}"#,
        r#"{"pid":"7"}"#,
        "",
    ] {
        assert_eq!(served_by(unnamed.as_bytes()), None, "{unnamed}");
    }
}

#[test]
fn only_complete_receipts_are_an_answer() {
    let whole = |status: &str, codex: &str| {
        let mut checks: serde_json::Map<_, _> = CHECKS
            .iter()
            .map(|name| ((*name).to_owned(), "ok".into()))
            .collect();
        checks.insert("codex".into(), codex.into());
        serde_json::json!({"status": status, "version": "v", "checks": checks})
    };
    let read = |reply: &Value| parse(reply.to_string().as_bytes());
    let ready = Receipt::Ready {
        version: "v".into(),
    };
    assert_eq!(read(&whole("ready", "ok")), Some(ready));
    let unready = Receipt::Unready {
        version: "v".into(),
        stale: false,
        failed: vec!["codex".into()],
    };
    assert_eq!(read(&whole("unready", "missing")), Some(unready));
    let absent = serde_json::json!({"status": "absent", "checks": {"daemon": "absent"}});
    assert_eq!(read(&absent), Some(Receipt::Absent));
    let mut partial = whole("ready", "ok");
    partial["checks"].as_object_mut().unwrap().remove("gateway");
    let mut versionless = whole("ready", "ok");
    versionless.as_object_mut().unwrap().remove("version");
    for refused in [
        partial,
        versionless,
        whole("ready", "missing"),
        whole("unready", "ok"),
        serde_json::json!({"status": "absent", "checks": {"codex": "missing"}}),
        serde_json::json!({"status": "absent", "checks": {"daemon": "absent", "state": "ok"}}),
        serde_json::json!({"status": "ready", "version": "v", "checks": {"binary": "ok"}}),
    ] {
        assert_eq!(read(&refused), None, "{refused}");
    }
}
