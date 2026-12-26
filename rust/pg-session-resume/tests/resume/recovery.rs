//! Reconciliation and lane admission after interruptions.

use super::*;
use pg_session_resume::lock::Lock;

#[test]
fn absent_owner_receipt_retries_only_after_recovery_and_delay() {
    let mut t = Trial::new("opencode");
    t.tick(2048);
    let id = t.host.claims[0].id.clone();
    let dir = t.rig._dir.path().join("launch/resume-claims");
    fs::create_dir_all(&dir).unwrap();
    let guard = Lock::acquire(&dir.join(format!("{id}.lock"))).unwrap();

    for age in [59, 60, 61] {
        t.host.now = START + age;
        t.tick(2048);
        assert!(t.row()["resume"]["claim"]["failed_at"].is_null());
    }
    drop(guard);
    t.tick(2048);
    assert_eq!(t.row()["resume"]["claim"]["failed_at"], START + 61);
    assert_eq!(t.row()["resume"]["claim"]["failure"], "wrapper-not-started");
    t.host.now = START + 120;
    t.tick(2048);
    assert_eq!(t.host.claims.len(), 1);
    t.host.now += 1;
    t.tick(2048);
    assert_eq!(t.host.claims.len(), 2);
    assert_ne!(t.host.claims[1].id, id);
    assert_eq!(t.host.claims[1].round, 1);
}

#[test]
fn unpublished_exec_stays_ambiguous_and_reports_once() {
    let mut t = Trial::new("opencode");
    t.tick(2048);
    let id = t.host.claims[0].id.clone();
    t.sidecar(&id, false);
    let path = t
        .rig
        ._dir
        .path()
        .join(format!("launch/resume-claims/{id}.json"));
    let mut body = common::read(&path);
    for key in ["child", "launched_at", "launched_ns", "prompt"] {
        body[key] = Value::Null;
    }
    body["spawned"] = json!(false);
    fs::write(path, body.to_string()).unwrap();
    for age in [60, 300] {
        t.host.now = START + age;
        t.tick(2048);
        assert_eq!(t.host.claims.len(), 1);
        assert!(t.row()["resume"]["claim"]["failed_at"].is_null());
    }
    assert_eq!(
        t.host
            .lines
            .iter()
            .filter(|l| l.contains("reason=exec-outcome-unknown"))
            .count(),
        1
    );
}

#[test]
fn newer_launch_wins_even_when_predecessor_stopped_later() {
    let mut t = Trial::new("opencode");
    let mut predecessor = t.row();
    predecessor["session_name"] = json!("predecessor");
    predecessor["ts"] = json!(999);
    predecessor["run_id"] = json!("run-old");
    predecessor["resume"]["launch_ts"] = json!(999);
    predecessor["resume"]["launch_run"] = json!("run-old");
    predecessor["stopped_ts"] = json!(START + 1);
    predecessor["resume"]["stopped_ts"] = json!(START + 1);
    fs::write(
        t.rig.cfg.launch_dir.join("predecessor.json"),
        predecessor.to_string(),
    )
    .unwrap();
    write(
        &t.rig,
        "lane-a.resume.json",
        &json!({
            "state":"stopped", "session_name":"writer-0644", "handle":"the-thread",
            "launch_ts":1000, "stopped_ts":START, "round":0
        })
        .to_string(),
    );

    t.tick(2048);
    assert_eq!(t.row()["resume"]["claim"]["id"], t.host.claims[0].id);
    assert_eq!(lane_copy(&t.rig)["launch_run"], "run-a");
    t.sidecar(&t.host.claims[0].id, false);
    t.tick(2048);
    let projection = lane_copy(&t.rig);
    assert_eq!(projection["state"], "running");
    assert_eq!(projection["session_name"], "writer-0644");
    assert_eq!(projection["launch_run"], "run-a");

    write(
        &t.rig,
        "lane-a.resume.json",
        &json!({
            "state":"stopped", "session_name":"predecessor", "handle":"the-thread",
            "launch_ts":999, "stopped_ts":START + 1, "round":0
        })
        .to_string(),
    );
    t.tick(2048);
    assert_eq!(lane_copy(&t.rig)["state"], "running");
    assert_eq!(lane_copy(&t.rig)["launch_run"], "run-a");
}

#[test]
fn other_rows_with_live_pending_or_claim_evidence_veto_admission() {
    for kind in ["live", "pending-stop", "unresolved-claim"] {
        let mut t = Trial::new("opencode");
        let mut older = t.row();
        older["session_name"] = json!("other");
        older["ts"] = json!(900);
        older["resume"]["launch_ts"] = json!(900);
        let path = t.rig.cfg.launch_dir.join("other.json");
        match kind {
            "live" => {
                older["state"] = json!("running");
                older.as_object_mut().unwrap().remove("stopped_ts");
            }
            "pending-stop" => fs::write(path.with_extension("pending"), "{}").unwrap(),
            _ => {
                older["resume"]["claim"] = json!({
                    "id":"other-claim", "lane":"lane-a", "round":1, "head":HEAD,
                    "cwd":t.rig.wt, "offset":0, "number":1
                })
            }
        }
        fs::write(&path, older.to_string()).unwrap();
        for _ in 0..2 {
            t.tick(2048);
            assert!(t.host.claims.is_empty(), "{kind}");
        }
        assert_eq!(
            t.host
                .lines
                .iter()
                .filter(|l| l.contains(&format!("reason=lane-{kind}")))
                .count(),
            1
        );
        fs::remove_file(path).unwrap();
        t.tick(2048);
        assert_eq!(t.host.claims.len(), 1);
    }
}

#[test]
fn transcript_receipt_rejects_unreadable_identity_but_accepts_reused_pid() {
    let mut t = Trial::new("codex");
    t.tick(2048);
    t.sidecar(&t.host.claims[0].id, false);
    t.user(PROMPT);
    t.host.proc_unknown = true;
    t.tick(2048);
    assert_eq!(t.row()["resume"]["round"], 0);
    t.host.proc_unknown = false;
    t.host.procs.insert(90, 55);
    t.host.procs.insert(91, 56);
    t.tick(2048);
    assert_eq!(t.row()["resume"]["round"], 1);
}

#[test]
fn a_late_claude_roster_entry_recovers_stop_target() {
    let mut t = Trial::new("claude");
    t.tick(2048);
    t.sidecar(&t.host.claims[0].id, false);
    t.user(PROMPT);
    t.tick(2048);
    assert!(t.row()["job_id"].is_null());
    t.host.activity = Some(START + 2);
    t.host.now = START + 2 + t.rig.cfg.idle_s;
    t.host.resumed_job = Some("newjob01".into());
    assert_eq!(reap_idle(&mut t.host, &t.rig.cfg), 0);
    assert_eq!(t.row()["state"], "stopped");
    assert_eq!(t.host.runs[0].1, ["claude", "stop", "newjob01"]);
}

#[test]
fn an_exhausted_valid_round_does_not_hide_a_later_valid_pair() {
    let mut t = Trial::new("opencode");
    t.host.fail_run = true;
    for now in [START, START + 60, START + 120] {
        t.host.now = now;
        t.tick(2048);
    }
    write(
        &t.rig,
        "lane-a.findings.0000000002.head",
        &format!("{HEAD}\n"),
    );
    write(&t.rig, "lane-a.findings.0000000002.txt", "Another review");
    t.host.fail_run = false;
    t.tick(2048);
    assert_eq!(
        t.host
            .claims
            .iter()
            .map(|claim| claim.round)
            .collect::<Vec<_>>(),
        [1, 1, 1, 2]
    );
}

#[test]
fn simultaneous_lane_admissions_reserve_ram() {
    let mut t = Trial::new("opencode");
    let mut other = t.row();
    other["lane"] = json!("lane-b");
    other["session_name"] = json!("other");
    fs::write(t.rig.cfg.launch_dir.join("other.json"), other.to_string()).unwrap();
    write(&t.rig, "lane-b.status", &format!("HEAD: {HEAD}\n"));
    write(
        &t.rig,
        "lane-b.findings.0000000001.head",
        &format!("{HEAD}\n"),
    );
    write(&t.rig, "lane-b.findings.0000000001.txt", "Fix other lane.");
    t.host.mem = vec![2048];
    t.tick(2048);
    assert_eq!(t.host.claims.len(), 1);
    assert!(t
        .host
        .lines
        .iter()
        .any(|l| l.contains("lane=lane-b") && l.contains("reason=ram-insufficient")));
}

#[test]
fn unreadable_launch_record_defers_without_repeating_the_log() {
    let mut t = Trial::new("opencode");
    fs::write(t.rig.cfg.launch_dir.join("bad.json"), "truncated").unwrap();
    for _ in 0..2 {
        assert_eq!(
            resume_findings(&mut t.host, &t.rig.cfg, t.rig._dir.path(), 2048),
            1
        );
    }
    assert_eq!(
        t.host
            .lines
            .iter()
            .filter(|l| l.contains("reason=launch-records-unreadable"))
            .count(),
        1
    );
    assert!(t.host.claims.is_empty());
}

#[test]
fn transcript_replacement_surfaces_its_own_diagnostic() {
    let mut t = Trial::new("codex");
    t.tick(2048);
    t.sidecar(&t.host.claims[0].id, false);
    let renamed = t.rig._dir.path().join("previous.jsonl");
    let original = t.host.transcript.as_ref().unwrap();
    fs::rename(original, renamed).unwrap();
    fs::write(original, "").unwrap();
    t.user(PROMPT);
    t.tick(2048);
    assert_eq!(t.row()["resume"]["round"], 0);
    assert!(t
        .host
        .lines
        .iter()
        .any(|line| line.starts_with("event=resume-receipt-unreadable ")
            && line.contains("reason=transcript-replaced-or-truncated")));
}
