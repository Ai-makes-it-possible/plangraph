//! A worker role compacts at its handoff cap and gets no handover order from the guard.
use super::sandbox::{Launcher, Sandbox, SID};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    process::Stdio,
    time::{SystemTime, UNIX_EPOCH},
};

const KEYS: [&str; 4] = [
    "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
    "CLAUDE_CODE_IDLE_COMPACT_MIN_TOKENS",
    "AUTOOS_CTX_HANDOFF",
    "AUTOOS_CTX_HARD",
];

/// Every test of this module, under the name the harness lists and runs it by.
pub(super) const TESTS: [(&str, fn()); 10] = [
    (
        "compaction::coordinator_uses_policy_and_installs_hooks",
        coordinator_uses_policy_and_installs_hooks,
    ),
    (
        "compaction::a_worker_role_compacts_at_its_handoff_cap",
        a_worker_role_compacts_at_its_handoff_cap,
    ),
    (
        "compaction::the_number_follows_the_policy_file",
        the_number_follows_the_policy_file,
    ),
    (
        "compaction::a_coordinating_role_keeps_hard_cap_plus_50000",
        a_coordinating_role_keeps_hard_cap_plus_50000,
    ),
    (
        "compaction::a_worker_session_gets_no_handover_order",
        a_worker_session_gets_no_handover_order,
    ),
    (
        "compaction::a_dry_run_writes_no_override",
        a_dry_run_writes_no_override,
    ),
    (
        "compaction::a_failed_override_write_only_warns",
        a_failed_override_write_only_warns,
    ),
    (
        "compaction::a_worker_restart_prompt_is_checked_against_the_worker_window",
        a_worker_restart_prompt_is_checked_against_the_worker_window,
    ),
    (
        "compaction::coordinator_launch_keeps_state_and_session_age",
        coordinator_launch_keeps_state_and_session_age,
    ),
    (
        "compaction::state_file_requires_a_compaction_profile",
        state_file_requires_a_compaction_profile,
    ),
];

fn sandbox(role: &str, handoff: u64, hard: u64) -> Sandbox {
    let s = Sandbox::new(&Launcher::Rust(None));
    let file = "router/ops/fleet-launch-policy.json";
    let mut policy = s.json(file);
    policy["caps"]["roles"][role] = json!({"handoff": handoff, "hard": hard});
    s.write_json(file, policy);
    s
}

/// Launch `role` with the guard directory the production guard reads, and return the
/// window of the launch environment and of the session's settings file.
fn launched(s: &Sandbox, role: &str) -> (Value, Value) {
    let out = s
        .launch(role)
        .env_remove("CTX_GUARD_SESSION_DIR")
        .env("FLEET_COMPACT_WINDOW", "600000")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", s.normalize(&out.stderr));
    let spec = s.json(&format!("state/launch/{role}.json"));
    let settings: Value =
        serde_json::from_str(&fs::read_to_string(spec["settings_path"].as_str().unwrap()).unwrap())
            .unwrap();
    (s.json("child.json")["window"].clone(), settings)
}

fn assert_window(settings: &Value, window: &str, handoff: &str, hard: &str) {
    let found: Vec<_> = KEYS.iter().map(|key| &settings["env"][key]).collect();
    assert_eq!(found, [window, window, handoff, hard], "{settings}");
}

fn a_worker_role_compacts_at_its_handoff_cap() {
    let s = sandbox("writer", 250_000, 300_000);
    let (launch_env, settings) = launched(&s, "writer");
    assert_eq!(launch_env, "250000");
    assert_window(&settings, "250000", "250000", "300000");
    assert!(s
        .path("state/launch-settings/worker-250000-300000.json")
        .is_file());
}

fn the_number_follows_the_policy_file() {
    let s = sandbox("writer", 180_000, 220_000);
    let (launch_env, settings) = launched(&s, "writer");
    assert_eq!(launch_env, "180000");
    assert_window(&settings, "180000", "180000", "220000");
}

fn a_coordinating_role_keeps_hard_cap_plus_50000() {
    let s = sandbox("plan", 700_000, 800_000);
    let (launch_env, settings) = launched(&s, "plan");
    assert_eq!(launch_env, "850000");
    assert_window(&settings, "850000", "700000", "800000");
    let guard = s.json(&format!("xdg/claude-hooks/ctx-guard-session/{SID}.json"));
    assert_eq!(guard["off"], Value::Null, "{guard}");
}

/// Run the installed guard wrapper over a compacted transcript above the handoff cap.
fn guard_output(s: &Sandbox, session: &str) -> String {
    let rows = concat!(
        r#"{"type":"agent-name","agentName":"writer-0001"}"#,
        "\n",
        r#"{"type":"system","subtype":"compact_boundary"}"#,
        "\n",
        r#"{"type":"assistant","message":{"usage":{"input_tokens":260000}}}"#,
        "\n"
    );
    let transcript = s.path("transcript.jsonl");
    fs::write(&transcript, rows).unwrap();
    let hook = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/hooks/ctx_guard_session.py");
    let mut child = s
        .python_command()
        .arg(hook)
        .env("AUTOOS_CTX_HANDOFF", "250000")
        .env("AUTOOS_CTX_HARD", "300000")
        .env("AUTOOS_HANDOFF_CHECK", s.path("missing-checker"))
        .env(
            "PLANGRAPH_TEST_FLEET_SPAWND",
            super::spawnd_env::spawnd_binary(),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let payload = json!({"hook_event_name": "PostToolUse", "transcript_path": transcript,
        "session_id": session, "cwd": s.path("work")});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn a_worker_session_gets_no_handover_order() {
    use std::os::unix::fs::PermissionsExt;
    let s = sandbox("writer", 250_000, 300_000);
    launched(&s, "writer");
    let path = format!("xdg/claude-hooks/ctx-guard-session/{SID}.json");
    assert_eq!(s.json(&path)["off"], true);
    let mode = fs::metadata(s.path(&path)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(guard_output(&s, SID), "");
    let control = guard_output(&s, "control-session");
    assert!(control.contains("HANDOFF-NOW"), "{control}");

    // A respawn writes the override again for the session it starts.
    fs::remove_file(s.path(&path)).unwrap();
    let out = s
        .launch("writer")
        .env_remove("CTX_GUARD_SESSION_DIR")
        .arg("--respawn")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", s.normalize(&out.stderr));
    assert_eq!(s.json(&path)["off"], true);
}

fn a_dry_run_writes_no_override() {
    let s = sandbox("writer", 250_000, 300_000);
    let out = s.launch("writer").arg("--dry-run").output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", s.normalize(&out.stderr));
    let preview = s.normalize(&out.stdout);
    assert!(
        preview.contains("CLAUDE_CODE_AUTO_COMPACT_WINDOW=250000 "),
        "{preview}"
    );
    s.no_launch();
}

fn a_failed_override_write_only_warns() {
    let s = sandbox("writer", 250_000, 300_000);
    fs::write(s.path("guard"), "not a directory").unwrap();
    let out = s.launch("writer").output().unwrap();
    let stderr = s.normalize(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.contains("fleet-launch: warning: context guard override"),
        "{stderr}"
    );
    assert!(s.normalize(&out.stdout).contains("fleet-launch: started "));
}

fn a_worker_restart_prompt_is_checked_against_the_worker_window() {
    let s = sandbox("writer", 250_000, 300_000);
    fs::write(s.path("work/handoff.md"), "# Fixture handoff\n").unwrap();
    fs::write(
        s.path("work/handoff.card.md"),
        "# writer card · writer-0001 · 2026-11-22T05:00Z\n",
    )
    .unwrap();
    s.write_json(
        "state/launch/writer.json",
        json!({"name":"writer", "cwd":s.path("work"), "card":"handoff.card.md",
            "handoff":"handoff.md"}),
    );
    for (window, warns) in [("250000", false), ("350000", true)] {
        fs::write(
            s.path("prompt"),
            format!("Keep the compact window at {window}.\n"),
        )
        .unwrap();
        let out = s
            .launch("writer")
            .args(["--respawn", "--dry-run"])
            .output()
            .unwrap();
        let stderr = s.normalize(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{stderr}");
        assert_eq!(
            stderr.contains("compact window 350000; expected 250000"),
            warns,
            "{window}: {stderr}"
        );
        assert_eq!(
            stderr.contains("prompt text is outdated"),
            warns,
            "{window}: {stderr}"
        );
    }
}

/// An opted-in coordinator uses the policy window and binds all three hooks to its launch.
fn coordinator_uses_policy_and_installs_hooks() {
    let s = sandbox("plan", 180_000, 220_000);
    let file = "hosts.json";
    let mut policy = s.json(file);
    policy["worker_roles"] = json!(["writer", "plan"]);
    policy["compacting_roles"]["plan"] = json!({});
    s.write_json(file, policy);
    let (window, settings) = launched(&s, "plan");
    assert_eq!(window, "180000");
    assert_window(&settings, "180000", "180000", "220000");
    assert_eq!(settings["hooks"]["SessionStart"][0]["matcher"], "compact");
    assert_eq!(settings["hooks"]["PreCompact"][0]["matcher"], "");
    assert!(settings["hooks"]["PostToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .contains("session-compaction"));
    let config = s.json(&format!("xdg/claude-hooks/ctx-guard-session/{SID}.json"));
    assert_eq!(config["off"], true);
    let record: Value =
        serde_json::from_slice(&fs::read(config["compaction_record"].as_str().unwrap()).unwrap())
            .unwrap();
    assert_eq!(record["session_id"], SID);
    assert_eq!(
        record["compaction_limits"],
        json!({"max_compactions": 5, "max_age_s": 86400, "handoff_update_percent": 85})
    );
    let name = record["session_name"].as_str().unwrap();
    assert_eq!(
        record["state_file"],
        json!(s.path(&format!("state/launch/sessions/{name}.handoff.md")))
    );
}

/// Read the current epoch second, as serialized in launch records.
fn epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Launch, resume in place, and start a successor through the normal launcher.
fn coordinator_launch_keeps_state_and_session_age() {
    let s = sandbox("writer", 180_000, 220_000);
    let mut policy = s.json("hosts.json");
    policy["compacting_roles"]["writer"] = json!({"state_file":"policy.md"});
    s.write_json("hosts.json", policy);
    let launch = |args: &[&str]| {
        let out = s.launch("writer").args(args).output().unwrap();
        assert!(out.status.success(), "{}", s.normalize(&out.stderr));
        s.json("state/launch/writer.json")
    };
    let fresh = epoch();
    let mut first = launch(&["--state-file", "caller.md"]);
    assert_eq!(first["state_file"], json!(s.path("work/caller.md")));
    assert!((fresh..=epoch()).contains(&first["started_at"].as_u64().unwrap()));
    let name = first["session_name"].as_str().unwrap().to_owned();
    let numbered = format!("state/launch/sessions/{name}.json");
    first["started_at"] = json!(42);
    s.write_json(&numbered, first);
    let resumed = launch(&["--respawn", "--session", &name]);
    assert_eq!(resumed["session_id"], SID);
    assert_eq!(resumed["started_at"], 42);
    assert_eq!(resumed["state_file"], json!(s.path("work/caller.md")));
    let explicit = launch(&["--respawn", "--session", &name, "--state-file", "new.md"]);
    assert_eq!(explicit["state_file"], json!(s.path("work/new.md")));
    let mut without_state = explicit;
    without_state.as_object_mut().unwrap().remove("state_file");
    s.write_json(&numbered, without_state);
    let fallback = launch(&["--respawn", "--session", &name]);
    assert_eq!(fallback["state_file"], json!(s.path("work/policy.md")));

    let mut policy = s.json("hosts.json");
    policy["compacting_roles"]["writer"]["state_file"] = json!("later-policy.md");
    s.write_json("hosts.json", policy);

    // A role-level respawn starts a new ID and retains the configured handoff path.
    let successor = "98765432-1234-1234-1234-123456789abc";
    let handoff = s.path("work/handoff.md");
    fs::write(&handoff, "# Fixture handoff\n").unwrap();
    fs::write(
        s.path("work/handoff.card.md"),
        format!("# writer card · {name} · 2026-11-22T05:00Z\n"),
    )
    .unwrap();
    fs::write(s.path("child.stdout"), format!("{successor}\n")).unwrap();
    let fresh = epoch();
    let next = launch(&["--respawn", "--handoff", handoff.to_str().unwrap()]);
    assert_eq!(next["session_id"], successor);
    assert!((fresh..=epoch()).contains(&next["started_at"].as_u64().unwrap()));
    assert_eq!(next["state_file"], fallback["state_file"]);
}

/// An inapplicable state file is refused before starting the role.
fn state_file_requires_a_compaction_profile() {
    let s = sandbox("writer", 180_000, 220_000);
    let out = s
        .launch("writer")
        .args(["--state-file", "caller.md"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", s.normalize(&out.stderr));
    assert!(s
        .normalize(&out.stderr)
        .contains("--state-file requires a compacting role"));
    s.no_launch();
}
