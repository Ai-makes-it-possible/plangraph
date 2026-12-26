//! The real wrapper passes the original settings to each harness's argv.

use super::*;

/// The real wrapper preserves launch policy and keeps the findings positional.
#[test]
fn claude_and_codex_receive_the_original_handle_settings_and_prompt() {
    for (harness, settings, expected) in [
        (
            "claude",
            json!({
                "permission_mode":"bypassPermissions", "model":"fixture-model", "effort":"high",
                "mcp":"fixture mcp.json", "settings_path":"fixture settings.json",
                "disallowed_tools":"Artifact,SendFeedback,Workflow,ReportFindings,AskUserQuestion,FixtureTool",
                "append_system_prompt":"--fixture instructions\nSecond line."
            }),
            vec![
                "--bg",
                "--resume",
                "session",
                "--permission-mode",
                "bypassPermissions",
                "--model",
                "fixture-model",
                "--effort",
                "high",
                "--strict-mcp-config",
                "--mcp-config=fixture mcp.json",
                "--settings",
                "fixture settings.json",
                "--disallowed-tools=Artifact,SendFeedback,Workflow,ReportFindings,AskUserQuestion,FixtureTool",
                "--append-system-prompt=--fixture instructions\nSecond line.",
                "--",
                PROMPT,
            ],
        ),
        (
            "claude",
            json!({"session_name":"routing-0042"}),
            vec![
                "--bg", "--resume", "session", "--permission-mode", "bypassPermissions",
                "--disallowed-tools=Artifact,SendFeedback,Workflow,ReportFindings", "--", PROMPT,
            ],
        ),
        (
            "claude",
            json!({}),
            vec![
                "--bg", "--resume", "session", "--permission-mode", "bypassPermissions",
                "--disallowed-tools=Artifact,SendFeedback,Workflow,ReportFindings,AskUserQuestion", "--", PROMPT,
            ],
        ),
        (
            "codex",
            json!({
                "model":"fixture-model", "effort":"high", "sandbox_mode":"workspace-write",
                "approval_policy":"never"
            }),
            vec![
                "exec",
                "resume",
                "session",
                "--model",
                "fixture-model",
                "-c",
                "model_reasoning_effort=\"high\"",
                "-c",
                "sandbox_mode=\"workspace-write\"",
                "-c",
                "approval_policy=\"never\"",
                "--",
                PROMPT,
            ],
        ),
    ] {
        let launch = Launch::new(false);
        let path = launch.state.join("launch/sessions/writer.json");
        let mut row = common::read(&path);
        row["agent"] = json!(harness);
        row["thread_id"] = json!("session");
        row["session_id"] = json!("session");
        row.as_object_mut()
            .unwrap()
            .extend(settings.as_object().unwrap().clone());
        fs::write(path, row.to_string()).unwrap();
        write_ready_executable(
            launch.program.with_file_name(harness),
            "#!/bin/sh\ntest -n \"${FIXTURE_OUTPUT:-}\" || exit 0\nprintf '%s\\0' \"$@\" > \"$FIXTURE_OUTPUT\"\n",
        );
        let result = launch.command().output().unwrap();
        assert!(result.status.success(), "{result:?}");
        let argv = fs::read_to_string(&launch.output).unwrap();
        assert_eq!(
            argv.strip_suffix('\0')
                .unwrap()
                .split('\0')
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn a_wrapper_cannot_execute_a_claim_already_retired_by_the_tick() {
    let launch = Launch::new(false);
    let path = launch.state.join("launch/sessions/writer.json");
    let mut row = common::read(&path);
    row["resume"]["claim"]["failed_at"] = json!(1001);
    row["resume"]["claim"]["failure"] = json!("wrapper-not-started");
    fs::write(path, row.to_string()).unwrap();
    let out = launch.command().output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("invalid-launch-claim"));
    assert!(!launch.output.exists());
    assert!(!launch.sidecar.exists());
}

/// The actual failure to write the first owner record can be recovered by the tick.
#[test]
fn failed_first_sidecar_write_recovers_as_a_definite_failure() {
    let launch = Launch::new(false);
    let blocker = launch.sidecar.with_extension("json.tmp");
    fs::create_dir_all(&blocker).unwrap();
    let out = launch.command().output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("claim-sidecar-write"));
    assert!(!launch.output.exists());
    fs::remove_dir(blocker).unwrap();

    let cfg = pg_session_resume::engine::Config {
        launch_dir: launch.state.join("launch/sessions"),
        pr_dir: launch.r.cfg.pr_dir.clone(),
        idle_s: launch.r.cfg.idle_s,
        allow: vec![],
    };
    let mut host = common::Fake::new(1060);
    assert_eq!(
        pg_session_resume::resume::resume_findings(&mut host, &cfg, &launch.state, 2048),
        0
    );
    let rec = common::read(&cfg.launch_dir.join("writer.json"));
    assert_eq!(rec["resume"]["claim"]["failed_at"], 1060);
    assert_eq!(rec["resume"]["claim"]["failure"], "wrapper-not-started");
    host.now = 1120;
    host.head = Some(launch.head.clone());
    host.wt_id = launch.host().worktree_id(&launch.r.wt);
    assert_eq!(
        pg_session_resume::resume::resume_findings(&mut host, &cfg, &launch.state, 2048),
        0
    );
    assert_eq!(host.claims.len(), 1);
    assert_ne!(host.claims[0].id, CLAIM);
}
