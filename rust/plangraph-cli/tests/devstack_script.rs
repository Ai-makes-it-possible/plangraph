//! `tools/devstack.sh` against fake tools. Its `sleep` is injected, so a wait is measured in
//! poll ticks and never in elapsed time.
#![cfg(unix)]

use pg_worker_core::executable_test_support::write_executable;
use std::fs;
use std::path::Path;
use std::process::Command;

/// Health polls the script is allowed before it gives up on a server that never gets healthy.
const HEALTH_TICKS: usize = 30;

/// A server that records its pid and crashes, and a health probe that never succeeds.
const CRASHING_TEMPORAL: &str = r#"#!/bin/sh
if [ "$1" = server ]; then echo "$$" > "$HOME/server.pid"; fi
exit 1
"#;

/// One tick of the fake clock: count it, then let the crashed server be gone before returning.
/// The loop bound only keeps a broken fixture from hanging.
const TICK: &str = r#"#!/bin/sh
echo tick >> "$HOME/ticks"
n=0
while [ ! -s "$HOME/server.pid" ] || kill -0 "$(cat "$HOME/server.pid")" 2>/dev/null; do
  n=$((n + 1))
  [ "$n" -lt 500 ] || exit 1
  /bin/sleep 0.02
done
"#;

#[test]
fn a_dying_start_dev_child_fails_within_one_poll_tick() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/devstack.sh");
    let home = tempfile::tempdir().unwrap();
    let (bin, state) = (home.path().join("bin"), home.path().join("state"));
    fs::create_dir(&bin).unwrap();
    write_executable(bin.join("temporal"), CRASHING_TEMPORAL);
    write_executable(bin.join("sleep"), TICK);

    let output = Command::new("bash")
        .arg(script)
        .arg("start")
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("DEVSTACK_STATE", &state)
        .env("DEVSTACK_PG_MODE", "docker")
        .env("DEVSTACK_HEALTH_TIMEOUT", HEALTH_TICKS.to_string())
        .env("TEMPORAL_CLI", bin.join("temporal"))
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("exited; last log lines"), "{stderr}");
    let ticks = fs::read_to_string(home.path().join("ticks")).unwrap_or_default();
    assert!(
        ticks.lines().count() <= 1,
        "the script kept polling a dead server for {} of {HEALTH_TICKS} ticks",
        ticks.lines().count()
    );
    assert!(!state.join("temporal.pid").exists());
}
