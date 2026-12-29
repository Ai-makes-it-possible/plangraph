use super::tests::{Computer, Sleeper};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::symlink};

/// A joined job supplies a missing record role before its exact worker supplies a fallback.
#[test]
fn joined_claude_worker_uses_the_first_known_role() {
    for (run_role, job_role, expected) in [
        (Some("review"), Some("implement"), "reviewer"),
        (None, Some("implement"), "writer"),
        (None, None, "reviewer"),
    ] {
        let computer = Computer::new();
        computer.put(
            "state/runs/run-a/record.json",
            json!({"run_id":"run-a","session_id":"shared","role":run_role}),
        );
        computer.put(
            "home/.claude/jobs/worker/state.json",
            json!({"sessionId":"shared","state":"working","pid":51,
                "procStart":"10000","role":job_role}),
        );
        computer.process(
            51,
            1,
            100,
            &["claude", "--permission-mode", "plan"],
            "home/trees/worker",
        );
        let rows = computer.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["name"], "run-a");
        assert_eq!(rows[0]["folder"], "worker");
        assert_eq!(rows[0]["role"], expected);
    }
}

/// The published role comes from the first usable fact, independently of the wait.
#[test]
fn roles_follow_record_order_mode_and_fleet_name() {
    let computer = Computer::new();
    let tree = "home/trees/build";
    let sleeper = Sleeper::new();
    let pid = sleeper.0.id();
    computer.started(
        pid,
        1,
        sleeper.1,
        &["codex", "-s", "read-only", "--prompt-file", "write.md"],
        tree,
    );
    computer.put(
        "state/runs/first/record.json",
        json!({"run_id":"first","status":"running",
        "role":"test","pid":pid,"pid_start":sleeper.1}),
    );
    let reviewer = Sleeper::new();
    let review_pid = reviewer.0.id();
    computer.started(
        review_pid,
        1,
        reviewer.1,
        &["codex", "exec", "-s", "read-only"],
        tree,
    );
    computer.put(
        "state/runs/unknown/record.json",
        json!({"run_id":"unknown","status":"running",
        "role":"opaque-record-role","pid":review_pid,"pid_start":reviewer.1}),
    );
    computer.put(
        "home/trees/build/write.md",
        "---\nname: batch-writer\n---\n",
    );
    computer.put(
        "home/trees/build/research.md",
        "# skills/research/SKILL.md\n",
    );
    computer.put(
        "home/trees/build/long.md",
        format!("{}\nYou are a reviewer.", "x".repeat(262_144)),
    );
    computer.put(
        "home/trees/build/late.md",
        format!("{}You are a reviewer.", "\n".repeat(20)),
    );
    let cases: [(&[&str], Value); 20] = [
        (
            &[
                "codex",
                "exec",
                "--sandbox",
                "read-only",
                "--prompt-file",
                "write.md",
            ],
            json!("writer"),
        ),
        (
            &[
                "codex",
                "exec",
                "-s=read-only",
                "--prompt-file=missing-secret.md",
            ],
            json!("reviewer"),
        ),
        (&["claude", "--permission-mode", "plan"], json!("reviewer")),
        (&["opencode", "run", "--agent", "build"], json!("writer")),
        (&["gemini", "--approval-mode=plan"], json!("reviewer")),
        (&["agy", "--prompt-file=research.md"], json!("researcher")),
        (&["claude"], json!("coordinator")),
        (&["codex", "exec", "--prompt-file", "long.md"], Value::Null),
        (&["codex", "exec", "--prompt-file", "late.md"], Value::Null),
        (&["codex", "exec", "--", "--sandbox=read-only"], Value::Null),
        (
            &["codex", "exec", "--sandbox=workspace-write"],
            json!("writer"),
        ),
        (
            &["codex", "exec", "--prompt-file", "missing-secret.md"],
            Value::Null,
        ),
        (
            &["claude", "-p", "--permission-mode", "acceptEdits"],
            json!("builder"),
        ),
        (&["claude", "--permission-mode=plan"], json!("reviewer")),
        (&["agy", "--mode", "plan"], json!("reviewer")),
        (&["agy", "--mode", "accept-edits"], json!("writer")),
        (
            &[
                "codex",
                "exec",
                "--model",
                "mode-fixture",
                "You are a reviewer.\nsecret-fixture-omitted",
            ],
            json!("reviewer"),
        ),
        (
            &["opencode", "run", "--agent", "lean-review"],
            json!("reviewer"),
        ),
        (
            &["claude", "--name", "fixture-fleet-45"],
            json!("coordinator"),
        ),
        (
            &["codex", "resume", "fixture-session", "-s", "read-only"],
            json!("reviewer"),
        ),
    ];
    for (pid, (argv, _)) in (101..).zip(&cases) {
        computer.process(pid, 1, 100, argv, tree);
    }
    computer.put(
        "home/.claude/sessions/107.json",
        json!({"procStart":"10000","name":"fleet-42","nameSource":"user"}),
    );
    computer.put(
        "home/.claude/sessions/114.json",
        json!({"procStart":"10000","name":"fleet-43","nameSource":"user"}),
    );
    computer.put("builder.md", "You are a build agent.\n");
    fs::create_dir_all(computer.path("proc/113/fd")).unwrap();
    symlink(computer.path("builder.md"), computer.path("proc/113/fd/0")).unwrap();
    computer.process(130, 111, 101, &["cargo", "test"], tree);
    let view = computer.view();
    let rows = view["agents"].as_array().unwrap();
    let row = |name: &str| rows.iter().find(|row| row["name"] == name).unwrap();
    assert_eq!(row("first")["role"], "tester");
    assert_eq!(row("unknown")["role"], "reviewer");
    for (pid, (argv, expected)) in (101..).zip(cases) {
        let name = match pid {
            107 => "fleet-42".into(),
            114 => "fleet-43".into(),
            _ => format!("{}-{pid}", argv[0]),
        };
        assert_eq!(row(&name)["role"], expected, "{name}");
    }
    assert_eq!(row("codex-111")["wait"], "tests");
    for private in [
        "missing-secret",
        "secret-fixture-omitted",
        "write.md",
        "You are",
        "opaque-record-role",
        "fixture-fleet-45",
    ] {
        assert!(!view.to_string().contains(private));
    }
}
