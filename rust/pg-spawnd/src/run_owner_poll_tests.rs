use super::*;
use std::{fs, process::Command};

#[test]
/// The serving poller updates the projection and settles a receipt without a caller or socket.
fn daemon_polls_and_persists_an_owner_end() {
    const CHILD: &str = "PG_TEST_DAEMON_OWNER_END";
    if std::env::var_os(CHILD).is_none() {
        let fixture = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .env(CHILD, fixture.path())
            .env("XDG_CONFIG_HOME", fixture.path().join("config"))
            .env("PG_SPAWND_ADAPTER", fixture.path().join("adapter"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let root = PathBuf::from(std::env::var_os(CHILD).unwrap());
    let config = root.join("config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("ps-hosts.json"),
        r#"{"hosts":[{"name":"fixture-owner","target":"fixture"}]}"#,
    )
    .unwrap();
    let state = root.join("state");
    let path = state.join("runs/run-fixture/record.json");
    let local = json!({"run_id":"run-fixture", "host":"fixture-owner", "origin_receipt":true,
        "status":"running", "role":"implement", "started":1});
    lifecycle::publish(&state, &path, &local).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.join("adapter"),
        r#"#!/bin/sh
printf '%s\n' '{"hosts":{"fixture-owner":{"rows":[{"seq":1,"run_id":"run-fixture","role":"implement","status":"completed","started":1,"ended":2,"exit_code":0}],"next_cursor":1,"more":false}}}'
"#,
    );
    let _watch = Poller::start(&state).expect("daemon took ownership of polling");
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let row = records::read_record_file(&path)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        if row["status"] == "completed" {
            assert_eq!(row["owner_freshness"], "current");
            assert_eq!(row["ended"], 2);
            break;
        }
        assert!(Instant::now() < deadline, "daemon did not settle {row}");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(state.join("run-lifecycle/owner-projection.json").is_file());
}
