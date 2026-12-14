use super::sessions::{expected, session_context, silent, Session, Usage};
use crate::oversight::finding::Severity;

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
