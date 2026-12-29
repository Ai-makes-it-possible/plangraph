//! Fleet boot recovery configuration through the spawner CLI.
#![cfg(target_os = "linux")]

use pg_worker_core::executable_test_support::write_executable;
use serde_json::json;
use std::{fs, process::Command};

/// A locally recorded ready session reaches the same inbox check regardless of fleet policy.
fn assert_direct_ready_reaches_inbox(route: &str) {
    let fixture = tempfile::tempdir().unwrap();
    let path = |name: &str| fixture.path().join(name);
    fs::create_dir_all(path("ops")).unwrap();
    fs::create_dir_all(path("state/launch")).unwrap();
    let sid = "11111111-1111-1111-1111-111111111111";
    write_executable(
        path("claude"),
        format!("#!/bin/sh\necho '[{{\"sessionId\":\"{sid}\",\"name\":\"build-0002\"}}]'\n"),
    );
    write_executable(
        path("ssh"),
        "#!/bin/sh\nprintf '%s\\n' '[{\"sessionId\":\"older\",\"name\":\"build-0001\",\"state\":\"blocked\"}]' '@@plangraph-daemon' '0' 'file' '{\"workers\":{}}'\n",
    );
    write_executable(path("plangraph"), "#!/bin/sh\necho fixture-inbox\nexit 3\n");
    write_executable(
        path("pg-spawnd"),
        fs::read(env!("CARGO_BIN_EXE_pg-spawnd")).unwrap(),
    );
    let write = |name, value: serde_json::Value| fs::write(path(name), value.to_string()).unwrap();
    write(
        "ops/fleet-launch-policy.json",
        json!({"hosts": [{"name": "box-b", "ssh": route}]}),
    );
    write(
        "state/launch/build.json",
        json!({"host": "box-a", "model": "m", "effort": "e", "prompt_file": "prompt.md"}),
    );
    fs::write(path("handoff.md"), "ready").unwrap();
    write(
        "marker.json",
        json!({"session_id": sid, "handoff": path("handoff.md")}),
    );
    let out = Command::new(path("pg-spawnd"))
        .env_clear()
        .env("HOME", fixture.path())
        .env("PATH", fixture.path())
        .env("FLEET_LOCAL_HOST", "box-a")
        .env("PLANGRAPH_FLEET_OPS", path("ops"))
        .env("ROUTING_STATE_DIR", path("state"))
        .args(["session-lifecycle", "successor"])
        .arg(path("marker.json"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        stderr.contains("handoff-check refused (3): fixture-inbox"),
        "{stderr}"
    );
}

/// An exited remote worker's record with a readable roster leaves direct ready alone.
#[test]
fn direct_ready_ignores_an_older_remote_row_without_a_worker() {
    assert_direct_ready_reaches_inbox("box-b");
}

/// Even an invalid SSH route on another host leaves direct ready alone.
#[test]
fn direct_ready_ignores_an_invalid_route_on_another_host() {
    assert_direct_ready_reaches_inbox("invalid route");
}

/// Missing fleet ops is diagnosed before boot recovery tries to read the role roster.
#[test]
fn boot_resume_reports_missing_ops_and_accepts_an_explicit_roles_file() {
    let fixture = tempfile::tempdir().unwrap();
    let ops = fixture.path().join("missing-ops");
    let state = fixture.path().join("state");
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command
        .env_clear()
        .env("HOME", fixture.path())
        .env("PLANGRAPH_FLEET_OPS", &ops)
        .env("ROUTING_STATE_DIR", &state)
        .args(["session-lifecycle", "boot-resume"]);

    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("fleet ops directory"), "{stderr}");
    assert!(stderr.contains(ops.to_str().unwrap()), "{stderr}");
    assert!(stderr.contains("PLANGRAPH_FLEET_OPS"), "{stderr}");
    let alert = fs::read_to_string(state.join("inbox/L0.md")).unwrap();
    assert_eq!(alert.lines().count(), 1, "{alert}");
    assert!(alert.contains("fleet ops directory"), "{alert}");

    let roles = fixture.path().join("required-roles.json");
    fs::write(&roles, "[]").unwrap();
    let output = command
        .env("ROUTING_REQUIRED_ROLES", &roles)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    fs::create_dir(&ops).unwrap();
    fs::rename(&roles, ops.join("required-roles.json")).unwrap();
    let output = command
        .env_remove("ROUTING_REQUIRED_ROLES")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// The watchdog's call renders the same bytes as a recycle and keeps the output on failure.
#[test]
fn restart_prompt_command_uses_the_same_bytes_and_leaves_output_on_failure() {
    let fixture = tempfile::tempdir().unwrap();
    let path = |name: &str| fixture.path().join(name);
    let (original, output) = (path("brief.md"), path("restart.md"));
    fs::write(
        &original,
        "Restart from handoff /a.md. Run `resume-digest` first.\n\
         Restart from handoff /b.md. Run `plangraph resume-digest --role routing` first.\n\
         Role: x\nRestart from handoff /example.md is quoted here.\n",
    )
    .unwrap();
    fs::write(path("empty.md"), "").unwrap();
    fs::write(path("binary.md"), [0xff, 0xfe]).unwrap();
    let line =
        "Restart from handoff /new.md. Run `plangraph resume-digest --role routing` first.\n";
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .env_clear()
            .env("HOME", fixture.path())
            .current_dir(fixture.path())
            .args(["session-lifecycle", "restart-prompt", "--role", "routing"])
            .args(["--handoff", "/new.md", "--output", "restart.md"])
            .args(extra)
            .output()
            .unwrap()
    };
    let rendered = |extra: &[&str]| {
        let out = run(extra);
        assert!(out.status.success(), "{extra:?}: {out:?}");
        fs::read_to_string(&output).unwrap()
    };
    assert_eq!(
        rendered(&["--original", "brief.md"]),
        format!("{line}\nRole: x\nRestart from handoff /example.md is quoted here.\n")
    );
    assert_eq!(rendered(&[]), line);
    assert_eq!(rendered(&["--original", "empty.md"]), line);
    assert_eq!(rendered(&["--minimal"]), line);

    fs::write(&output, "previous").unwrap();
    for (extra, code, reason) in [
        (&["--original", "gone.md"][..], 1, "original_missing"),
        (&["--original", "binary.md"][..], 1, "original_unreadable"),
        (&["--original", "."][..], 1, "original_unreadable"),
        (&["--minimal", "--original", "brief.md"][..], 2, "usage:"),
        (&["--role", "other"][..], 2, "usage:"),
        (&["--unknown"][..], 2, "usage:"),
    ] {
        let out = run(extra);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{extra:?}: {stderr}");
        assert!(stderr.contains(reason), "{extra:?}: {stderr}");
        assert_eq!(
            fs::read_to_string(&output).unwrap(),
            "previous",
            "{extra:?}"
        );
    }
}
