use super::keeper::health;
use crate::oversight::finding::Severity;

/// The deployed health response clears the unreachable streak.
#[test]
fn keeper_accepts_the_deployed_health_contract() {
    let body = br#"{"status":"ok","claim_preflight_s":180}"#.to_vec();
    let (signals, streak) =
        health(Ok(body), 2, 2, || panic!("health has no schema field")).unwrap();
    assert!(signals.is_empty());
    assert_eq!(streak, 0);
}

#[test]
fn invalid_json_from_keeper_fires() {
    let (signals, _) = health(Ok(b"not-json".to_vec()), 0, 2, || Ok(1)).unwrap();
    assert_eq!(signals[0].subject, "invalid-json");
    assert_eq!(signals[0].severity, Severity::Urgent);
}

#[test]
fn schema_mismatch_fires() {
    let body = serde_json::json!({"status":"ok","schema_version":2}).to_string();
    let (signals, _) = health(Ok(body.into_bytes()), 0, 2, || Ok(1)).unwrap();
    assert_eq!(signals[0].subject, "schema-mismatch");
}

/// X2. An additive ledger migration does not make either supported schema unhealthy.
#[test]
fn accepts_both_the_startup_and_latest_native_schema() {
    use crate::keeper_deployment_schema::{LATEST, VERSION};
    for version in VERSION..=LATEST {
        let body = serde_json::json!({"status":"ok","schema_version":version}).to_string();
        assert!(health(Ok(body.into_bytes()), 0, 2, || Ok(VERSION))
            .unwrap()
            .0
            .is_empty());
    }
}

#[test]
fn keeper_down_still_writes_the_finding() {
    use crate::oversight::{
        config::{Config, BUILTIN},
        inbox::{Reading, Store},
    };

    let config = Config::parse(BUILTIN).unwrap();
    let check = config
        .check
        .iter()
        .find(|check| check.id == "keeper.health")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let (signals, streak) = health(Err("offline".into()), 0, 2, || Ok(1)).unwrap();
    assert!(signals.is_empty());
    let (signals, _) = health(Err("offline".into()), streak, 2, || Ok(1)).unwrap();
    store
        .edit(|inbox| {
            inbox.observe(
                &Reading {
                    host: "fixture",
                    check: "keeper.health",
                    probe: None,
                    dedup: &check.dedup,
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
    let finding = inbox.list("overseer", 10_000)[0];
    assert_eq!(finding.severity, Severity::Urgent);
    assert_eq!(finding.key, "keeper.health:fixture:unreachable");
}

#[test]
fn missing_applied_schema_version_is_blind() {
    for body in [
        serde_json::json!({"status":"ok","schema_version":null}),
        serde_json::json!({"status":"ok","schema_version":0}),
    ] {
        let reply = Ok(serde_json::to_vec(&body).unwrap());
        assert_eq!(
            health(reply, 0, 2, || Ok(1)).unwrap_err(),
            "keeper health omits its applied schema version"
        );
    }
}

/// A minute timer reads twice within 60 seconds of silence, and the second read alarms.
#[test]
fn a_keeper_silent_for_sixty_seconds_raises_the_host_alert() {
    use crate::oversight::config::{Config, BUILTIN};
    let config = Config::parse(BUILTIN).unwrap();
    let check = config.check.iter().find(|row| row.id == "keeper.health");
    let check = check.unwrap();
    let mut failures = 0;
    let mut last = None;
    let mut alarmed_at = None;
    // The timer is accurate to a second, so a start can come 59 seconds after the last one.
    for now in [0, 59] {
        if crate::oversight::schedule::is_due(&crate::oversight::clock::FakeClock(now), check, last)
        {
            last = Some(now);
            let (signals, streak) =
                health(Err("down".into()), failures, check.limit, || Ok(1)).unwrap();
            failures = streak;
            alarmed_at = (!signals.is_empty()).then_some(now);
        }
    }
    assert_eq!(alarmed_at, Some(59));
}
