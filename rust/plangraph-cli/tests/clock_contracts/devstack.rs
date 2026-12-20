use std::{fs, process::Command};

/// A dead Temporal child exits on the first simulated health tick.
#[test]
fn dying_start_dev_child_fails_fast() {
    let state = tempfile::tempdir().unwrap();
    let ticks = state.path().join("ticks");
    let outcome = Command::new("bash")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/devstack.sh"
        ))
        .arg("start")
        .env("DEVSTACK_STATE", state.path())
        .env("DEVSTACK_PG_MODE", "docker")
        .env("DEVSTACK_HEALTH_TIMEOUT", "30")
        .env("TEMPORAL_CLI", "/bin/false")
        .env("PG_FIXTURE_TICKS", &ticks)
        .env(
            "BASH_FUNC_sleep%%",
            r#"() { printf '%s\n' "$1" >> "$PG_FIXTURE_TICKS"; }"#,
        )
        .env(
            "BASH_FUNC_kill%%",
            r#"() { if [ "$1" = -0 ]; then [ ! -s "$PG_FIXTURE_TICKS" ]; else return 1; fi; }"#,
        )
        .output()
        .unwrap();
    assert_eq!(outcome.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&outcome.stderr);
    assert!(
        stderr.contains("server process") && stderr.contains("exited"),
        "{stderr}"
    );
    assert_eq!(fs::read_to_string(ticks).unwrap(), "1\n");
    assert!(!state.path().join("temporal.pid").exists());
}
