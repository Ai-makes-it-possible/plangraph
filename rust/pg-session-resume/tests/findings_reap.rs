mod common;

use common::{record, rig, write, Fake, HEAD};
use pg_session_resume::engine::reap_idle;
use pg_session_resume::lock::Lock;
use serde_json::json;

/// Without job state, only a verified departure permits a stop before the idle window.
#[test]
fn reaping_claude_requires_worker_departure_when_idle_and_job_evidence_are_missing() {
    let r = rig("writer", json!({"agent":"claude", "job_id":null}));
    let mut host = Fake::new(3000);
    host.job = None;
    host.activity = Some(host.now - 1);
    assert_eq!(reap_idle(&mut host, &r.cfg), 0);
    assert_ne!(record(&r, "writer")["state"], "stopped");

    host.claude_gone = true;
    assert_eq!(reap_idle(&mut host, &r.cfg), 0);
    assert_eq!(record(&r, "writer")["state"], "stopped");
    assert!(host.runs.is_empty());
    assert!(host.terminated.is_empty());
}

/// Reap defers only for an eligible unconsumed findings pair.
#[test]
fn pending_round_keeps_session_from_reaping() {
    for (head, prompt, stopped_round, protects) in [
        (format!("{HEAD}\n"), "Fix the bug", 0, true),
        (format!("{}\n", "c".repeat(40)), "Fix the bug", 0, false),
        ("bad\n".into(), "Fix the bug", 0, false),
        (format!("{HEAD}\n"), "\0", 0, false),
        (format!("{HEAD}\n"), "Fix the bug", 1, false),
    ] {
        let r = rig("writer", json!({"resume": {"round": stopped_round}}));
        write(&r, "lane-a.status", &format!("HEAD: {HEAD}\n"));
        write(&r, "lane-a.findings.0000000001.head", &head);
        write(&r, "lane-a.findings.0000000001.txt", prompt);
        let mut host = Fake::new(3000);
        host.activity = Some(1000);
        assert_eq!(reap_idle(&mut host, &r.cfg), 0);
        assert_eq!(host.runs.is_empty(), protects);
        assert_eq!(record(&r, "writer")["state"] == "stopped", !protects);
    }
}

/// A busy lane lock or invalid lane leaves the writer running with one diagnostic.
#[test]
fn reap_defers_while_the_publication_lock_is_busy_and_rejects_invalid_lanes() {
    for (lane, reason) in [
        ("lane-a", "findings-lock-busy"),
        ("../escape", "invalid-lane"),
    ] {
        let r = rig("writer", json!({"lane": lane}));
        let _lock = Lock::acquire(&r.cfg.pr_dir.join("lane-a.findings.lock")).unwrap();
        let before = record(&r, "writer");
        let mut host = Fake::new(3000);
        host.activity = Some(1000);
        assert_eq!(reap_idle(&mut host, &r.cfg), 0);
        assert_eq!(reap_idle(&mut host, &r.cfg), 0);
        assert!(host.runs.is_empty());
        assert_eq!(record(&r, "writer"), before);
        assert_eq!(
            host.lines
                .iter()
                .filter(|line| line.contains(&format!("why={reason}")))
                .count(),
            1
        );
        assert!(!r._dir.path().join("escape.findings.lock").exists());
    }
}

/// The publication lock remains held until the stop has been recorded.
#[test]
fn reap_holds_the_publication_lock_through_termination() {
    let r = rig(
        "writer",
        json!({"agent": "codex", "thread_id": "thread", "pid": 45, "pid_start": 2}),
    );
    let path = r.cfg.pr_dir.join("lane-a.findings.lock");
    let mut host = Fake::new(3000);
    host.activity = Some(1000);
    host.procs.insert(45, 2);
    host.lane_lock_on_terminate = Some(path.clone());
    host.lane_lock_on_stop_log = Some((path.clone(), r.cfg.launch_dir.join("writer-0644.json")));
    assert_eq!(reap_idle(&mut host, &r.cfg), 0);
    assert_eq!(host.terminated, [(45, 2)]);
    assert!(Lock::acquire(&path).is_some());
}

#[test]
fn stale_findings_and_runtime_refusal_are_each_logged_once() {
    let r = rig("writer", json!({}));
    write(&r, "lane-a.status", &format!("HEAD: {HEAD}\n"));
    write(
        &r,
        "lane-a.findings.0000000001.head",
        &format!("{}\n", "c".repeat(40)),
    );
    write(&r, "lane-a.findings.0000000001.txt", "Fix the bug");
    let mut host = Fake::new(3000);
    host.activity = Some(1000);
    host.job.as_mut().unwrap().state = "blocked".into();
    for _ in 0..3 {
        assert_eq!(reap_idle(&mut host, &r.cfg), 0);
    }
    for cause in ["head-mismatch", "job-blocked"] {
        assert_eq!(
            host.lines
                .iter()
                .filter(|line| line.contains(cause))
                .count(),
            1
        );
    }
}

#[test]
fn orphan_head_does_not_keep_idle_writer() {
    let r = rig("writer", json!({}));
    write(&r, "lane-a.status", &format!("HEAD: {HEAD}\n"));
    write(&r, "lane-a.findings.0000000001.head", &format!("{HEAD}\n"));
    let mut host = Fake::new(3000);
    host.activity = Some(1000);
    assert_eq!(reap_idle(&mut host, &r.cfg), 0);
    assert_eq!(record(&r, "writer")["state"], "stopped");
}

#[test]
fn an_absent_status_directory_still_allows_a_locked_stop() {
    let r = rig("writer", json!({}));
    std::fs::remove_dir(&r.cfg.pr_dir).unwrap();
    let mut host = Fake::new(3000);
    host.activity = Some(1000);
    assert_eq!(reap_idle(&mut host, &r.cfg), 0);
    assert_eq!(record(&r, "writer")["state"], "stopped");
    assert!(r.cfg.pr_dir.join("lane-a.findings.lock").is_file());
}
