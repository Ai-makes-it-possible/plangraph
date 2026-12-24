//! The reads before a start end with the launch window, so the claims can still be given back.

use super::super::deadline::Deadlines;
use super::super::{live, Env, Transport};
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

struct Silent;

impl Transport for Silent {
    fn call(&self, _: &str, _: Option<Value>) -> Result<Value, String> {
        Err("not asked".into())
    }
}

/// A listing that stalls near the launch cutoff is given up at that cutoff.
#[test]
fn a_stalled_listing_ends_with_the_launch_window() {
    let home = tempfile::tempdir().unwrap();
    let at = |name: &str| home.path().join(name);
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
    let gate = live::Gate {
        home: home.path().into(),
        policy: at("policy.toml"),
        state: at("state"),
        setting: live::Setting::read(home.path()).unwrap(),
        now: || 0,
        computer: "fixture".into(),
        estimate_tokens: 0,
        resources: json!({}),
        env: Env::from([
            ("PLANGRAPH_PYTHON".into(), at("stall").display().to_string()),
            ("PLANGRAPH_HOST_NAME".into(), "fixture".into()),
            ("STALL_MARK".into(), at("listed").display().to_string()),
        ]),
        repo: home.path().into(),
        stopped: Default::default(),
    };
    let now = Instant::now();
    let _installed = Deadlines {
        work: now,
        launch: now + Duration::from_secs(2),
        hard: now + Duration::from_secs(60),
    }
    .install();
    let reason = gate.stop_before_spawn(&Silent);
    // No decision log is configured here: the grant is the first source that forbids the start.
    assert_eq!(reason.as_deref(), Some("decision_log_unconfigured"));
    assert!(at("listed").exists(), "the listing was not asked");
    assert!(
        now.elapsed() < Duration::from_secs(8),
        "{:?}",
        now.elapsed()
    );
}
