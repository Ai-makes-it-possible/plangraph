use super::sessions::{evaluate_census, expected, session_context, silent, Session, Usage};
use crate::oversight::finding::Severity;
use crate::oversight::{config, probe_fake::FakeProbe};

fn session() -> Session {
    Session {
        id: "session-fixture".into(),
        role: "orchestrator".into(),
        activity: Some(1000),
        open: Some(true),
        children: Some(false),
        usage: None,
    }
}

#[test]
fn silent_with_open_task_fires() {
    assert_eq!(
        silent(&session(), 1901, 900, 3600)
            .unwrap()
            .unwrap()
            .severity,
        Severity::Urgent
    );
}

#[test]
fn silent_without_task_does_not() {
    let row = Session {
        open: Some(false),
        ..session()
    };
    assert!(silent(&row, 1901, 900, 3600).unwrap().is_none());
}

#[test]
fn quiet_with_children_is_info() {
    let row = Session {
        children: Some(true),
        ..session()
    };
    assert_eq!(
        silent(&row, 1901, 900, 3600).unwrap().unwrap().severity,
        Severity::Info
    );
}

#[test]
fn ctx_85_warn_95_urgent() {
    let sample = |used| Usage {
        at: 1000,
        used,
        window: 1000,
    };
    assert_eq!(
        session_context("fixture", &[sample(850)], 85, 95)
            .unwrap()
            .severity,
        Severity::Warn
    );
    assert_eq!(
        session_context("fixture", &[sample(950)], 85, 95)
            .unwrap()
            .severity,
        Severity::Urgent
    );
}

#[test]
fn burn_projection_fires() {
    let history = [
        Usage {
            at: 1000,
            used: 400,
            window: 1000,
        },
        Usage {
            at: 1900,
            used: 650,
            window: 1000,
        },
    ];
    assert_eq!(
        session_context("fixture", &history, 85, 95)
            .unwrap()
            .severity,
        Severity::Urgent
    );
}

#[test]
fn missing_expected_role_fires() {
    let rows = [session()];
    let signals = expected(
        &rows,
        &["orchestrator".into(), "overseer".into()],
        1001,
        3600,
    );
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].subject, "overseer");
}

/// Unknown activity on one session leaves the rest of the census usable.
#[test]
fn unknown_session_state_keeps_silent_peer_signals() {
    let rows = vec![
        Session {
            open: None,
            ..session()
        },
        Session {
            activity: None,
            ..session()
        },
        Session {
            children: None,
            ..session()
        },
        session(),
    ];
    let mut check = config::Check::test("session.silent", 60);
    check.limit = 900;
    check.urgent = 3600;
    let observation = fixture_observation(&check, 1901, rows);
    assert_eq!(observation.signals.len(), 1);
    assert!(!observation.complete);
    assert!(observation.blind.unwrap().starts_with('3'));
}

/// Evaluate a fixture census under a controlled check and clock.
fn fixture_observation(check: &config::Check, now: i64, rows: Vec<Session>) -> super::Observation {
    evaluate_census(
        &super::Context {
            check,
            config: &config::Config::parse(config::BUILTIN).unwrap(),
            probe: &FakeProbe::default(),
            env: &Default::default(),
            roles: &Default::default(),
            home: std::path::Path::new("/fixture"),
            host: "fixture",
            prior: serde_json::Value::Null,
            now,
            heartbeat_age: None,
        },
        rows,
        0,
    )
    .unwrap()
}

/// A missing usage sample does not hide the usage or alert of a measured peer.
#[test]
fn unmeasured_session_keeps_context_peer_signals() {
    let mut check = config::Check::test("session.ctx", 60);
    check.limit = 85;
    check.urgent = 95;
    let observation = fixture_observation(
        &check,
        2000,
        vec![
            session(),
            Session {
                id: "measured".into(),
                usage: Some(Usage {
                    at: 2000,
                    used: 960,
                    window: 1000,
                }),
                ..session()
            },
        ],
    );
    assert_eq!(observation.signals[0].subject, "measured");
    assert_eq!(observation.data["measured"][0]["used"], 960);
    assert!(!observation.complete);
    assert!(observation.blind.is_some());
}

/// A live role with an unreadable activity source is unknown rather than absent.
#[test]
fn expected_role_with_unknown_activity_is_incomplete() {
    let mut row = session();
    row.activity = None;
    let mut config = config::Config::parse(config::BUILTIN).unwrap();
    config.expected_roles = vec!["orchestrator".into()];
    let result = evaluate_census(
        &super::Context {
            check: &config::Check::test("session.expected", 60),
            config: &config,
            probe: &FakeProbe::default(),
            env: &Default::default(),
            home: std::path::Path::new("/fixture"),
            host: "fixture",
            roles: &Default::default(),
            prior: serde_json::Value::Null,
            now: 1000,
            heartbeat_age: None,
        },
        vec![row],
        0,
    )
    .unwrap();
    assert!(!result.complete && result.blind.is_some());
    assert!(result.signals.is_empty());
}
