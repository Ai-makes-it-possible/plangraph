use super::*;

/// A transcript without a window can use either canonical context field.
#[test]
fn session_uses_canonical_registry_context_fields() {
    let registry = serde_json::json!({"models": {
        "advertised": {"context_advertised": 200000, "context_usable": {"tokens": 120000}},
        "usable": {"context_usable": {"tokens": 32000}}
    }});
    assert_eq!(model_window(&registry, "advertised"), Some(200000));
    assert_eq!(model_window(&registry, "usable"), Some(32000));
    assert_eq!(model_window(&registry, "unknown"), None);
}

#[test]
fn codex_rollout_resolver_preserves_the_runtime_path_shape() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".codex/sessions/2026/12/03");
    std::fs::create_dir_all(&dir).unwrap();
    let matching = dir.join("rollout-fixture-thread-a.jsonl");
    std::fs::write(&matching, "{}\n").unwrap();
    std::fs::write(dir.join("rollout-fixture-thread-b.jsonl"), "{}\n").unwrap();
    assert_eq!(codex_rollouts(home.path(), "thread-a"), [matching]);
    assert_eq!(
        task_marker(&serde_json::json!({"type":"event_msg","payload":{"type":"task_started"}})),
        Some(true)
    );
    assert_eq!(
        task_marker(&serde_json::json!({"type":"event_msg","payload":{"type":"turn_aborted"}})),
        Some(false)
    );
}

/// Launch identity gates live sessions, and the latest transcript tail supplies task and usage.
#[cfg(target_os = "linux")]
#[test]
fn reads_only_the_live_launch_and_its_transcript_tail() {
    use crate::oversight::{config, probe_fake::FakeProbe};
    use pg_worker_core::run::group_unix::proc_start_time;
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let records = home.path().join(".local/state/routing/launch/sessions");
    let transcript = home.path().join("rollout.jsonl");
    let pid = std::process::id();
    let start = proc_start_time(Path::new("/proc"), pid).unwrap();
    let mut probe = FakeProbe::default();
    for (name, pid_start, state) in [
        ("live", start, "running"),
        ("stopped", start, "stopped"),
        ("reused-pid", start + 1, "running"),
    ] {
        let record = json!({
            "agent":"codex", "thread_id":name, "name":"overseer",
            "session_name":"overseer-0001", "state":state,
            "pid":pid, "pid_start":pid_start, "transcript_path":transcript,
        });
        probe.file(
            records.join(format!("{name}.json")),
            1,
            100,
            record.to_string(),
        );
    }
    let tail = format!(
        "{}\n{}\n{}\n{}\n",
        " ".repeat(TAIL as usize),
        json!({"type":"event_msg","payload":{"type":"task_complete"}}),
        json!({"type":"event_msg","payload":{"type":"task_started"}}),
        json!({"timestamp":"1970-01-01T00:01:30Z","payload":{"info":{
            "last_token_usage":{"input_tokens":80},"model_context_window":100}}})
    );
    probe.file(transcript, 2, 100, tail);
    probe.file(records.join("corrupt.json"), 3, 100, "{");
    let (rows, missing) = read(
        &Context {
            check: &config::Check::test("session.silent", 60),
            config: &config::Config::parse(config::BUILTIN).unwrap(),
            probe: &probe,
            env: &Default::default(),
            home: home.path(),
            host: "fixture",
            roles: &Default::default(),
            prior: Value::Null,
            now: 100,
            heartbeat_age: None,
        },
        true,
    )
    .unwrap();
    assert_eq!(missing, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "live");
    assert_eq!(rows[0].role, "overseer");
    assert_eq!(rows[0].activity, Some(100));
    assert_eq!(rows[0].open, Some(true));
    let usage = rows[0].usage.as_ref().unwrap();
    assert_eq!((usage.at, usage.used, usage.window), (90, 80, 100));
}
