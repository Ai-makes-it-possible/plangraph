use super::{decision, registration_capacity};
use chrono::{TimeDelta, Utc};
use pg_worker_core::{hosts::HostRegistry, run::writer_history::proves_recent_local_writer};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const REGISTRY: &str = include_str!("../../../../docs/schemas/examples/hosts.example.json");

/// Register competing writers before taking the real admission lock.
fn with_admission(count: usize, check: impl FnOnce(Value, &HostRegistry)) {
    let state = tempfile::tempdir().unwrap();
    let registry = HostRegistry::from_json_str(REGISTRY).unwrap();
    let request = json!({
        "profile":{}, "places":4, "state":state.path(),
        "card":{"writer_cap":4,"feeder_pick_run":"run-fixture","host":"winbox"},
    });
    assert_eq!(decision(&request, "capacity").unwrap(), json!([0, 4]));
    let _writers: Vec<_> = (0..count)
        .map(|_| {
            pg_spawnd::external_run::Registered::start(
                state.path().to_owned(),
                json!({"run_kind":"external-harness","role":"implement","host":"code"}),
            )
            .unwrap()
        })
        .collect();
    let _lock = crate::state::writer_admission_lock_for(state.path(), Duration::ZERO).unwrap();
    check(request, &registry);
}

/// Make a Keeper attempt response with a chosen end age in seconds.
fn history(host: &str, age: i64, role: &str, class: &str) -> Value {
    let ended = Utc::now() - TimeDelta::seconds(age);
    json!([{
        "host":host,"role":role,"exit_class":class,
        "started_at":(ended - TimeDelta::seconds(60)).to_rfc3339(),
        "ended_at":ended.to_rfc3339(),
    }])
}

/// Evaluate evidence using the same deadline and sealed cap as the admission count.
fn capacity(
    request: &Value,
    registry: Option<&HostRegistry>,
    answer: Option<&Value>,
    end: Instant,
) -> Value {
    let sealed_cap = request["card"]["writer_cap"].as_u64();
    registration_capacity(request, Some(end), || {
        proves_recent_local_writer(answer, "code", registry, sealed_cap, end)
    })
    .unwrap()
}

/// Only a timely success on the local registry host permits the sealed limit.
#[test]
fn native_canary_requires_recent_local_writer_proof() {
    with_admission(1, |request, registry| {
        let end = Instant::now() + Duration::from_secs(30);
        let local = history("devbox", 60, "implement", "ok");
        let mut malformed = local.clone();
        malformed[0]["ended_at"] = json!("invalid");
        let mut reversed = local.clone();
        let future = Utc::now() + TimeDelta::seconds(60);
        reversed[0]["started_at"] = json!(future.to_rfc3339());
        for (name, rows) in [
            ("absent", json!([])),
            ("stale", history("devbox", 86_401, "implement", "ok")),
            ("wrong host", history("winbox", 60, "implement", "ok")),
            (
                "unregistered DNS name",
                history("code.other.invalid", 60, "implement", "ok"),
            ),
            ("malformed list", json!({"attempts": local.clone()})),
            ("malformed timestamp", malformed),
            ("reversed timestamps", reversed),
            ("future end", history("devbox", -10, "implement", "ok")),
            ("review", history("devbox", 60, "review", "ok")),
            ("failed", history("devbox", 60, "implement", "timeout")),
        ] {
            assert_eq!(
                capacity(&request, Some(registry), Some(&rows), end),
                json!([1, 1]),
                "{name}",
            );
        }
        assert_eq!(capacity(&request, Some(registry), None, end), json!([1, 1]));
        assert_eq!(capacity(&request, None, Some(&local), end), json!([1, 1]));
        assert_eq!(
            capacity(&request, Some(registry), Some(&local), Instant::now()),
            json!([1, 1])
        );
        assert_eq!(
            capacity(&request, Some(registry), Some(&local), end),
            json!([0, 4])
        );
        assert_eq!(decision(&request, "capacity").unwrap(), json!([1, 1]));
    });
}

/// A local success cannot add a slot to the cap carried by the admitted card.
#[test]
fn native_canary_proof_never_raises_the_sealed_cap() {
    with_admission(2, |mut request, registry| {
        let end = Instant::now() + Duration::from_secs(30);
        let history = history("code", 60, "implement", "ok");
        for (cap, expected) in [
            (json!(2), json!([2, 2])),
            (json!(1), json!([2, 1])),
            (json!(0), json!([2, 0])),
            (json!("4"), json!([2, 1])),
            (Value::Null, json!([2, 1])),
        ] {
            request["card"]["writer_cap"] = cap;
            assert_eq!(
                capacity(&request, Some(registry), Some(&history), end),
                expected
            );
        }
        request["card"]
            .as_object_mut()
            .unwrap()
            .remove("writer_cap");
        assert_eq!(
            capacity(&request, Some(registry), Some(&history), end),
            json!([2, 1])
        );
    });
}
