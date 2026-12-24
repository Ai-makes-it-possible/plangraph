//! The reads before a start end with the launch window, so the claims can still be given back.

use super::super::deadline::Deadlines;
use super::super::runtime::options;
use super::super::{live, places, Env, Transport};
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use std::time::{Duration, Instant};

struct Silent;

impl Transport for Silent {
    fn call(&self, _: &str, _: Option<Value>) -> Result<Value, String> {
        Err("not asked".into())
    }
}

/// A gate whose interpreter stalls, so that no listing and no quota read answers in time.
fn stalled_gate(home: &Path, clock: fn() -> i64) -> live::Gate {
    let at = |name: &str| home.join(name);
    std::fs::create_dir_all(at(".config/plangraph")).unwrap();
    std::fs::write(
        at(".config/plangraph/feeder-live.toml"),
        "live = true\ndecision = \"D-1\"\nstarts_per_hour = 1\nwriters = 1\nprojects = []\n",
    )
    .unwrap();
    std::fs::write(at("policy.toml"), "live_host = \"fixture\"\n").unwrap();
    write_private_executable(
        at("stall"),
        "#!/bin/sh\n: > \"$STALL_MARK\"\nexec /bin/sleep 12\n",
    );
    let mut options = options(home, &["--once".into()]).unwrap();
    options.policy = at("policy.toml");
    options.repo = home.into();
    options.clock = clock;
    live::Gate {
        home: home.into(),
        state: at("state"),
        options,
        setting: live::Setting::read(home).unwrap(),
        computer: "fixture".into(),
        estimate_tokens: 0,
        resources: json!({}),
        env: Env::from([
            ("PLANGRAPH_PYTHON".into(), at("stall").display().to_string()),
            ("PLANGRAPH_HOST_NAME".into(), "fixture".into()),
            ("STALL_MARK".into(), at("listed").display().to_string()),
        ]),
        batch: Default::default(),
        stopped: Default::default(),
    }
}

/// The gate's reads, with a launch window two seconds long.
fn stopped_after_dispatch(gate: &live::Gate) -> Option<String> {
    let now = Instant::now();
    let _installed = Deadlines {
        work: now,
        launch: now + Duration::from_secs(2),
        hard: now + Duration::from_secs(60),
    }
    .install();
    gate.stop_before_spawn(&Silent)
}

/// A listing that stalls near the launch cutoff is given up at that cutoff.
#[test]
fn a_stalled_listing_ends_with_the_launch_window() {
    let home = tempfile::tempdir().unwrap();
    let gate = stalled_gate(home.path(), || 0);
    let now = Instant::now();
    let reason = stopped_after_dispatch(&gate);
    // No decision log is configured here: the grant is the first source that forbids the start.
    assert_eq!(reason.as_deref(), Some("decision_log_unconfigured"));
    assert!(
        home.path().join("listed").exists(),
        "the listing was not asked"
    );
    assert!(
        now.elapsed() < Duration::from_secs(8),
        "{:?}",
        now.elapsed()
    );
}

/// A snapshot whose first read is over 60 seconds old decides nothing; at 60 it still does.
#[test]
fn a_snapshot_older_than_a_minute_starts_nothing() {
    static SLOW: AtomicI64 = AtomicI64::new(0);
    static EDGE: AtomicI64 = AtomicI64::new(0);
    // The first read takes the time zero; every later one says how old the snapshot is.
    let late: fn() -> i64 = || SLOW.fetch_add(1, SeqCst).min(1) * 61;
    let in_time: fn() -> i64 = || EDGE.fetch_add(1, SeqCst).min(1) * 60;
    for (clock, expected) in [
        (late, "facts_too_old"),
        (in_time, "decision_log_unconfigured"),
    ] {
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
