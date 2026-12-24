//! The reads before a start end with the launch window, so the claims can still be given back,
//! and within a minute of the second decision's first read.

use super::super::deadline::Deadlines;
use super::super::runtime::options;
use super::super::{live, places, Env, Policy};
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// A gate whose Keeper stalls, so that the first read of the second decision does not answer.
fn stalled_gate(home: &Path, monotonic: fn() -> Instant) -> live::Gate {
    let at = |name: &str| home.join(name);
    std::fs::create_dir_all(at(".config/plangraph")).unwrap();
    std::fs::write(
        at(".config/plangraph/feeder-live.toml"),
        "live = true\ndecision = \"D-1\"\nstarts_per_hour = 1\nwriters = 1\nprojects = []\n",
    )
    .unwrap();
    std::fs::write(at("policy.toml"), "live_host = \"fixture\"\n").unwrap();
    std::fs::write(at("token"), "fixture-token").unwrap();
    std::fs::create_dir_all(at("bin")).unwrap();
    write_private_executable(
        at("bin/curl"),
        "#!/bin/sh\n: > \"$STALL_MARK\"\nexec /bin/sleep 12\n",
    );
    let mut options = options(home, &["--once".into()]).unwrap();
    options.policy = at("policy.toml");
    options.repo = home.into();
    options.monotonic = monotonic;
    live::Gate {
        home: home.into(),
        state: at("state"),
        options,
        setting: live::Setting::read(home).unwrap(),
        computer: "fixture".into(),
        limits: Policy::default(),
        estimate_tokens: 0,
        resources: json!({}),
        env: Env::from([
            ("PATH".into(), at("bin").display().to_string()),
            ("PG_URL".into(), "http://fixture.invalid".into()),
            ("PG_TOKEN_FILE".into(), at("token").display().to_string()),
            ("PLANGRAPH_HOST_NAME".into(), "fixture".into()),
            ("STALL_MARK".into(), at("asked").display().to_string()),
        ]),
        passed_over: Default::default(),
        stopped: Default::default(),
    }
}

/// Why the gate, with a launch window two seconds long, lets no spawner run.
fn stopped_after_dispatch(gate: &live::Gate) -> Option<String> {
    let now = Instant::now();
    let _installed = Deadlines {
        work: now,
        launch: now + Duration::from_secs(2),
        hard: now + Duration::from_secs(60),
    }
    .install();
    gate.stop_before_spawn(&BTreeMap::new(), "status").err()
}

/// A read that stalls near the launch cutoff is given up at that cutoff.
#[test]
fn a_stalled_read_ends_with_the_launch_window() {
    let home = tempfile::tempdir().unwrap();
    let gate = stalled_gate(home.path(), Instant::now);
    let now = Instant::now();
    let reason = stopped_after_dispatch(&gate);
    assert_eq!(reason.as_deref(), Some("tick_deadline"));
    assert!(
        home.path().join("asked").exists(),
        "the Keeper was not asked"
    );
    assert!(
        now.elapsed() < Duration::from_secs(8),
        "{:?}",
        now.elapsed()
    );
}

/// A second decision whose first read is over 60 seconds old starts nothing; before that the
/// age is not what stops it.
#[test]
fn a_decision_older_than_a_minute_starts_nothing() {
    let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds));
    assert!(ago(61).is_some(), "the monotonic clock is too young");
    let late: fn() -> Instant = || Instant::now() - Duration::from_secs(61);
    let in_time: fn() -> Instant = || Instant::now() - Duration::from_secs(30);
    for (clock, expected) in [(late, "facts_too_old"), (in_time, "tick_deadline")] {
        let home = tempfile::tempdir().unwrap();
        let reason = stopped_after_dispatch(&stalled_gate(home.path(), clock));
        assert_eq!(reason.as_deref(), Some(expected));
    }
}

/// Valid JSON without a field its reader needs is as unreadable as a torn file.
#[test]
fn a_record_without_a_needed_field_is_unreadable() {
    let run = ".local/state/plangraph/runs/run-a/record.json";
    let session = ".local/state/routing/launch/sessions/hand.json";
    for (path, record, unreadable) in [
        (run, r#"{"run_id":"run-a","status":"running"}"#, false),
        (run, r#"{"status":"running"}"#, true),
        (run, r#"{"run_id":"run-a"}"#, true),
        (run, "[]", true),
        (
            session,
            r#"{"name":"writer","session_name":"hand","host":"a"}"#,
            false,
        ),
        (session, r#"{"name":"router"}"#, false),
        (session, r#"{"name":"writer","session_name":"hand"}"#, true),
        (session, r#"{"name":"writer","host":"a"}"#, true),
        (session, r#"{"session_name":"hand","host":"a"}"#, true),
        (
            session,
            r#"{"role":"writer","session_name":"hand","host":"a"}"#,
            true,
        ),
    ] {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, record).unwrap();
        let said = places::records_unreadable(&Env::new(), home.path());
        assert_eq!(said, unreadable, "{record}");
    }
}
