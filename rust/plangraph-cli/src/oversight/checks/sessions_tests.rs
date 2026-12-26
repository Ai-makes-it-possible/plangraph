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
    let home = tempfile::tempdir().unwrap();
    let config_dir = home.path().join(".config/plangraph");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
        config_dir.join("site.toml"),
        "[oversight]\noverseer_role = \"orchestrator\"\n",
    )
    .unwrap();
    let mut config = config::Config::parse(config::BUILTIN).unwrap();
    config.expected_roles = vec!["overseer".into()];
    row.role = "orchestrator".into();
    let result = evaluate_census(
        &super::Context {
            check: &config::Check::test("session.expected", 60),
            config: &config,
            probe: &FakeProbe::default(),
            env: &Default::default(),
            home: home.path(),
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

/// The fleet Claude launcher writes name, session ID, and job ID without procfs identity.
#[cfg(target_os = "linux")]
#[test]
fn claude_job_census_uses_main_assistant_usage_and_published_seat_name() {
    claude_job_census(false);
}

/// A relocated Claude config supplies both the live job and its transcript.
#[cfg(target_os = "linux")]
#[test]
fn claude_job_census_uses_the_configured_runtime_directory() {
    claude_job_census(true);
}

#[cfg(target_os = "linux")]
fn claude_job_census(relocated: bool) {
    use serde_json::{json, Value};
    let home = tempfile::tempdir().unwrap();
    let records = home.path().join(".local/state/routing/launch/sessions");
    let cwd = home.path().join("checkout");
    let cwd = cwd.to_str().unwrap();
    let claude = home.path().join(if relocated {
        "relocated-claude"
    } else {
        ".claude"
    });
    let mut env = std::collections::BTreeMap::new();
    if relocated {
        env.insert("CLAUDE_CONFIG_DIR".into(), claude.to_str().unwrap().into());
    }
    let mut probe = FakeProbe::default();
    for (job, state) in [
        ("job1", "working"),
        ("job2", "stopped"),
        ("job3", "corrupt"),
    ] {
        probe.file(
            records.join(format!("{job}.json")),
            1,
            100,
            json!({"agent":"claude","name":"orchestrator","session_name":"orchestrator-0001",
                "session_id":job,"job_id":job,"cwd":cwd,"context_window":400000})
            .to_string(),
        );
        let job_path = claude.join("jobs").join(job).join("state.json");
        let bytes = if state == "corrupt" {
            "{".into()
        } else {
            json!({"state":state,"inFlight":{"tasks":1}}).to_string()
        };
        probe.file(job_path, 2, 100, bytes);
    }
    let transcript = pg_session_resume::system::transcript_path(&claude, cwd, "job1");
    let events = [
        json!({"type":"assistant","timestamp":"1970-01-01T00:01:30Z",
               "message":{"usage":{"input_tokens":300000,"cache_read_input_tokens":10000}}}),
        json!({"type":"assistant","isSidechain":true,"message":{"usage":{"input_tokens":390000}}}),
        json!({"type":"user","message":{"usage":{"input_tokens":399000}}}),
    ];
    probe.file(
        transcript,
        3,
        95,
        events.map(|event| event.to_string()).join("\n"),
    );
    let ctx = super::Context {
        check: &config::Check::test("session.silent", 60),
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe: &probe,
        env: &env,
        home: home.path(),
        host: "fixture",
        roles: &Default::default(),
        prior: Value::Null,
        now: 200,
        heartbeat_age: None,
    };
    let (rows, unreadable) = super::sessions::read_sessions(&ctx, true).unwrap();
    assert_eq!(unreadable, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].role, "orchestrator");
    assert_eq!(rows[0].activity, Some(100));
    assert_eq!(rows[0].open, Some(true));
    assert!(silent(&rows[0], 200, 60, 3600).unwrap().is_some());
    assert!(expected(&rows, &["orchestrator".into()], 140, 60).is_empty());
    let usage = rows[0].usage.as_ref().unwrap();
    assert_eq!((usage.at, usage.used, usage.window), (90, 310000, 400000));
}

/// An OpenCode writer can publish task state without any transcript events.
#[cfg(target_os = "linux")]
#[test]
fn opencode_job_census_uses_runtime_turn_end_marker() {
    use serde_json::{json, Value};
    use std::{
        fs::File,
        path::Path,
        time::{Duration, UNIX_EPOCH},
    };
    let home = tempfile::tempdir().unwrap();
    let activity = home.path().join("activity");
    let marker = home.path().join("turn-end");
    let create = |path, seconds| {
        File::create(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    };
    create(&activity, 100);
    create(&marker, 99);
    let pid = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), pid).unwrap();
    let mut probe = FakeProbe::default();
    probe.file(
        home.path()
            .join(".local/state/routing/launch/sessions/overseer-0001.json"),
        1,
        100,
        json!({"agent":"opencode","opencode_session":"fixture","session_name":"overseer-0001",
            "pid":pid, "pid_start":start, "activity_path":activity,"turn_end_path":marker})
        .to_string(),
    );
    let ctx = super::Context {
        check: &config::Check::test("session.silent", 60),
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe: &probe,
        env: &Default::default(),
        home: home.path(),
        host: "fixture",
        roles: &Default::default(),
        prior: Value::Null,
        now: 200,
        heartbeat_age: None,
    };
    let read = || {
        let (rows, unreadable) = super::sessions::read_sessions(&ctx, false).unwrap();
        assert_eq!(unreadable, 0);
        assert_eq!(rows[0].role, "overseer");
        assert_eq!(rows[0].activity, Some(100));
        rows[0].open
    };
    assert_eq!(read(), Some(true));
    create(&marker, 101);
    assert_eq!(read(), Some(false));
}
