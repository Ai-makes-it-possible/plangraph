//! Fleet boot recovery configuration through the spawner CLI.
#![cfg(target_os = "linux")]

use std::{fs, process::Command};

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

#[test]
fn restart_prompt_command_uses_the_same_bytes_and_leaves_output_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_pg-spawnd"))
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .args(["session-lifecycle", "restart-prompt", "--role", "build-L1"])
            .args(["--handoff", "/new.md", "--output", "out.md"])
            .args(extra)
            .output()
            .unwrap()
    };
    let written = || std::fs::read_to_string(path("out.md")).unwrap();
    let line = "Restart from handoff /new.md. Run `plangraph resume-digest --role build-L1` first.";
    let write = |name: &str, text: &str| std::fs::write(path(name), text).unwrap();
    let example = "Example:\nRestart from handoff /quoted.md.\n";

    // Two stacked directives in one paragraph with the role text, with CRLF and a mark.
    write(
        "prompt.md",
        &format!("\u{feff}\r\nRestart from handoff /a.md. Run `resume-digest` first.\r\n\r\nRestart from handoff /b.md.\r\nRole: x\r\n{example}"),
    );
    assert!(run(&["--original", "prompt.md"]).status.success());
    assert_eq!(written(), format!("{line}\n\nRole: x\r\n{example}"));
    // The output is a source again, also with the launcher's generated preamble in front.
    write(
        "prompt.md",
        &format!("Restart from handoff /c.md.\n\nModel: m\nEffort: e\nCaps: handoff 1, hard 2.\nThis preamble is current and wins over any older handoff path, caps or window named below.\n\n{}", written()),
    );
    assert!(run(&["--original", "prompt.md"]).status.success());
    assert_eq!(written(), format!("{line}\n\nRole: x\r\n{example}"));
    // A body line that only looks like metadata stays.
    write(
        "prompt.md",
        "Restart from handoff /a.md.\nModel: the data model\n",
    );
    assert!(run(&["--original", "prompt.md"]).status.success());
    assert_eq!(written(), format!("{line}\n\nModel: the data model\n"));
    // Prose that begins like the generated preamble is not one: it has no numbers.
    let prose = "Model: ours\nEffort: all of it\nCaps: handoff by agreement, hard stop at close.\n";
    write(
        "prompt.md",
        &format!("Restart from handoff /a.md.\n{prose}"),
    );
    assert!(run(&["--original", "prompt.md"]).status.success());
    assert_eq!(written(), format!("{line}\n\n{prose}"));

    write("empty.md", "");
    for extra in [&[][..], &["--minimal"], &["--original", "empty.md"]] {
        assert!(run(extra).status.success(), "{extra:?}");
        assert_eq!(written(), format!("{line}\n\n"), "{extra:?}");
    }
    write("out.md", "old");
    std::fs::write(path("binary.md"), [0xff, 0xfe, 0x00]).unwrap();
    for (extra, code, word) in [
        (&["--original", "absent.md"][..], 1, "original_missing"),
        (&["--original", "binary.md"], 1, "original_unreadable"),
        (&["--original", "empty.md", "--minimal"], 2, "usage:"),
    ] {
        let out = run(extra);
        assert_eq!(out.status.code(), Some(code), "{extra:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(word),
            "{out:?}"
        );
        assert_eq!(written(), "old", "{extra:?}");
    }
}
