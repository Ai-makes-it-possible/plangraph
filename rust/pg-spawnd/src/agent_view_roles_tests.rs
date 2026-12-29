use super::tests::{Computer, Sleeper};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::symlink};

/// A PID recycled while reading the role evidence cannot supply that role.
#[test]
fn a_process_replaced_while_reading_its_role_is_omitted() {
    let computer = Computer::new();
    let folder = computer.path("proc/51");
    let argv = ["codex", "--prompt-file", "order.md"];
    computer.process(51, 1, 100, &argv, "home/trees/fixture");
    computer.put("home/trees/fixture/order.md", "You are a reviewer.\n");
    let found = super::current_evidence(&folder, 10_000, || {
        fs::remove_file(folder.join("cwd")).unwrap();
        computer.process(51, 1, 101, &argv, "home/trees/fixture");
        let argv = argv.map(str::to_owned);
        let agent = super::classify(&argv, &folder).unwrap();
        assert_eq!(agent.order_role, Some("reviewer"));
    });
    assert!(found.is_none(), "{found:?}");
}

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
            json!({"sessionId":"shared","state":"working","pid":51,"name":"fixture-worker-44",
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
    computer.put("home/trees/build/research.md", "---\nname: research\n---\n");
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
        (&["agy", "--prompt-file=research.md"], json!("research")),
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

/// Role declarations and Codex configuration overrides work through collection.
#[test]
fn launch_roles_require_a_declaration_and_accept_sandbox_config() {
    let computer = Computer::new();
    let cases: &[(&[&str], &str)] = &[
        (&["codex", "-c", "sandbox_mode=read-only"], "reviewer"),
        (
            &["codex", "--config", "sandbox_mode = 'workspace-write'"],
            "writer",
        ),
        (
            &["codex", "--config=sandbox_mode=\"read-only\""],
            "reviewer",
        ),
        (&["codex", "-csandbox_mode=workspace-write"], "writer"),
        (
            &[
                "codex",
                "--sandbox=read-only",
                "-c",
                "sandbox_mode=workspace-write",
            ],
            "reviewer",
        ),
        (
            &[
                "codex",
                "-s",
                "workspace-write",
                "Summarize skills/review/SKILL.md",
            ],
            "writer",
        ),
        (
            &["codex", "-s", "workspace-write", "Order\nname: review"],
            "writer",
        ),
        (
            &[
                "codex",
                "-s",
                "workspace-write",
                "--",
                "---\nname: review\n---\n",
            ],
            "reviewer",
        ),
    ];
    for (pid, (args, _)) in (101..).zip(cases) {
        computer.process(pid, 1, 100, args, "home/trees/fixture");
    }
    let rows = computer.rows();
    assert_eq!(rows.len(), cases.len());
    for (pid, (_, role)) in (101..).zip(cases) {
        let name = format!("codex-{pid}");
        let row = rows.iter().find(|row| row["name"] == name).unwrap();
        assert_eq!(row["role"], *role, "{name}");
    }
}

/// A live roster verifies a job even when its worker has no command line.
#[test]
fn verified_claude_job_uses_its_recorded_fleet_name_without_arguments() {
    let computer = Computer::new();
    let sleeper = Sleeper::new();
    let pid = sleeper.0.id();
    let start = sleeper.1.to_string();
    computer.started(pid, 1, sleeper.1, &["claude"], "home/trees/fixture");
    fs::remove_file(computer.path(&format!("proc/{pid}/cmdline"))).unwrap();
    for (job, name, role) in [
        ("verified", "fixture-fleet-51", None),
        ("explicit", "fixture-fleet-52", Some("review")),
        ("unverified", "fixture-fleet-53", None),
    ] {
        computer.put(
            &format!("home/.claude/jobs/{job}/state.json"),
            json!({"name":name,"sessionId":job,"state":"working","role":role}),
        );
    }
    computer.put(
        "home/.claude/daemon/roster.json",
        json!({"workers":{
            "verified":{"pid":pid,"procStart":start},
            "explicit":{"pid":pid,"procStart":start},
            "unverified":{"pid":pid},
        }}),
    );
    let rows = computer.rows();
    for (name, expected) in [
        ("fixture-fleet-51", json!("coordinator")),
        ("fixture-fleet-52", json!("reviewer")),
        ("fixture-fleet-53", Value::Null),
    ] {
        let row = rows
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("missing {name} in {rows:?}"));
        assert_eq!(row["role"], expected, "{name}");
    }
}
