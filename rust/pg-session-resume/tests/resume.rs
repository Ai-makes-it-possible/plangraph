mod common;

use common::{lane_copy, record, rig, write, Fake, Rig, HEAD, SID};
use pg_session_resume::engine::{reap_idle, stop_done};
use pg_session_resume::record::load_all;
use pg_session_resume::resume::{resume_findings, settled_receipt, DEFAULT_MIN_AVAILABLE_MIB};
use serde_json::{json, Value};
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::Write;
use std::time::{Duration, UNIX_EPOCH};

const PROMPT: &str = "Fix the findings.\n";
const START: u64 = 5000;

struct Trial {
    rig: Rig,
    host: Fake,
    agent: &'static str,
}

impl Trial {
    /// A stopped writer, matching reviewed head and one pending findings pair.
    fn new(agent: &'static str) -> Self {
        let handle = if agent == "claude" { SID } else { "the-thread" };
        let rig = rig(
            "writer",
            json!({
                "agent":agent, "thread_id":handle, "opencode_session":handle, "host":"fixture-host",
                "run_id":"run-a", "state":"stopped", "stopped_ts":START, "lifecycle_seq":1,
                "resume":{"handle":handle,"head":HEAD,"round":0,"worktree":"w1","launch_ts":1000,
                    "launch_run":"run-a","stopped_ts":START}
            }),
        );
        write(&rig, "lane-a.status", &format!("HEAD: {HEAD}\n"));
        write(
            &rig,
            "lane-a.findings.0000000001.head",
            &format!("{HEAD}\n"),
        );
        write(&rig, "lane-a.findings.0000000001.txt", PROMPT);
        let mut host = Fake::new(START);
        let transcript = rig._dir.path().join("transcript.jsonl");
        fs::write(&transcript, "").unwrap();
        host.transcript = Some(transcript);
        Self { rig, host, agent }
    }

    /// Reconstruct the resume pass from its durable records at the simulated clock time.
    fn tick(&mut self, min: u64) {
        assert_eq!(
            resume_findings(&mut self.host, &self.rig.cfg, self.rig._dir.path(), min),
            0
        );
    }

    /// Read the canonical record from disk after a tick.
    fn row(&self) -> Value {
        record(&self.rig, "writer")
    }

    /// Write the wrapper-side result independently of the simulated supervisor.
    fn sidecar(&self, named_claim: &str, exited: bool) {
        let claim = self.host.claims.last().unwrap();
        let dir = self.rig._dir.path().join("launch/resume-claims");
        fs::create_dir_all(&dir).unwrap();
        let body = json!({
            "claim":named_claim, "lane":claim.lane,"round":claim.round,"head":claim.head,"cwd":claim.cwd,
            "offset":claim.offset,"wrapper":{"pid":90,"start":11},"child":{"pid":91,"start":12},
            "spawned":true,"launched_at":START,"launched_ns":START*1_000_000_000,
            "prompt":PROMPT,"exit":if exited { json!({"code":0}) } else { Value::Null }
        });
        fs::write(dir.join(format!("{}.json", claim.id)), body.to_string()).unwrap();
    }

    /// Append a complete Claude or Codex user frame to the writer transcript.
    fn user(&self, content: &str) {
        let event = if self.agent == "claude" {
            json!({"type":"user", "message":{"role":"user","content":content}})
        } else {
            json!({"type":"event_msg", "payload":{"type":"user_message","message":content}})
        };
        let mut file = OpenOptions::new()
            .append(true)
            .open(self.host.transcript.as_ref().unwrap())
            .unwrap();
        writeln!(file, "{event}").unwrap();
    }
}

/// Admission checks memory, the exact head, and the original checkout before claiming.
#[test]
fn eligible_round_resumes_same_handle_and_refuses_stale_head_or_worktree() {
    for (available, min, attempts) in [
        (Some(2047), DEFAULT_MIN_AVAILABLE_MIB, 0),
        (Some(2048), DEFAULT_MIN_AVAILABLE_MIB, 1),
        (Some(2048), 3000, 0),
        (None, DEFAULT_MIN_AVAILABLE_MIB, 0),
    ] {
        let mut t = Trial::new("opencode");
        t.host.mem = available.into_iter().collect();
        t.tick(min);
        t.tick(min);
        assert_eq!(t.host.claims.len(), attempts);
        assert_eq!(t.row()["resume"]["handle"], "the-thread");
        assert_eq!(t.row()["resume"]["round"], 0);
        if attempts == 0 {
            assert_eq!(
                t.host
                    .lines
                    .iter()
                    .filter(|l| l.starts_with("event=resume-deferred ")
                        && l.contains("reason=ram-insufficient"))
                    .count(),
                1
            );
        } else {
            assert_eq!(t.host.claims[0].cwd, t.rig.wt);
        }
    }
    for why in [
        "no-lane-head",
        "head-superseded",
        "head-mismatch",
        "no-reviewed-head",
        "worktree-replaced",
        "worktree-dirty",
        "worktree-moved",
        "prompt-invalid",
    ] {
        let mut t = Trial::new("opencode");
        let wrong = "b".repeat(40);
        match why {
            "no-lane-head" => write(&t.rig, "lane-a.status", "HEAD: truncated"),
            "head-superseded" => write(&t.rig, "lane-a.status", &format!("HEAD: {wrong}\n")),
            "head-mismatch" => write(
                &t.rig,
                "lane-a.findings.0000000001.head",
                &format!("{wrong}\n"),
            ),
            "no-reviewed-head" => write(&t.rig, "lane-a.findings.0000000001.head", "invalid\n"),
            "worktree-replaced" => t.host.wt_id = Some("replacement".into()),
            "worktree-dirty" => t.host.clean = Some(false),
            "worktree-moved" => t.host.head = Some(wrong),
            "prompt-invalid" => write(&t.rig, "lane-a.findings.0000000001.txt", "\0"),
            _ => unreachable!(),
        };
        t.tick(2048);
        t.tick(2048);
        assert!(t.host.claims.is_empty());
        assert_eq!(
            t.host
                .lines
                .iter()
                .filter(|l| l.starts_with("event=resume-refused ")
                    && l.contains(&format!("reason={why}")))
                .count(),
            1,
            "{:?}",
            t.host.lines
        );
    }
}

/// The production pass advances the round only on the current claim's receipt.
#[test]
fn claim_only_advances_on_exact_user_message_or_bound_exec() {
    for agent in ["claude", "codex", "opencode"] {
        let mut t = Trial::new(agent);
        t.user(PROMPT);
        t.tick(2048);
        let claim = t.host.claims[0].id.clone();
        t.sidecar("different-claim", true);
        t.tick(2048);
        assert_eq!(t.row()["resume"]["round"], 0);
        t.sidecar(&claim, true);
        t.tick(2048);
        if agent != "opencode" {
            assert_eq!(t.row()["resume"]["round"], 0);
            t.user(&format!("Quote: {PROMPT}"));
            t.tick(2048);
            assert_eq!(t.row()["resume"]["round"], 0);
            t.user(PROMPT);
            t.tick(2048);
        }
        assert_eq!(t.row()["resume"]["round"], 1);
        assert_eq!(t.host.claims.len(), 1);
        t.tick(2048);
        assert_eq!(
            t.host
                .lines
                .iter()
                .filter(|l| l.starts_with("event=resume "))
                .count(),
            1
        );
        assert_eq!(
            t.host
                .lines
                .iter()
                .filter(|l| l.starts_with("event=resume-acked "))
                .count(),
            1
        );
        let rows = load_all(&t.rig.cfg.launch_dir);
        let archived =
            settled_receipt(t.rig._dir.path(), &t.rig.cfg.pr_dir, &rows[0], "lane-a", 1).unwrap();
        assert_eq!(archived.claim.id, claim);
        write(&t.rig, "lane-a.findings.0000000001.txt", "A changed prompt");
        assert!(
            settled_receipt(t.rig._dir.path(), &t.rig.cfg.pr_dir, &rows[0], "lane-a", 1).is_err()
        );
    }
}

/// Definite failure observes the elapsed-time and attempt ceilings across ticks.
#[test]
fn failed_launch_retries_three_times_without_consuming_the_round() {
    let mut t = Trial::new("opencode");
    t.host.fail_run = true;
    for (time, launches) in [
        (5000, 1),
        (4999, 1),
        (5059, 1),
        (5060, 2),
        (5119, 2),
        (5120, 3),
        (5180, 3),
    ] {
        t.host.now = time;
        t.tick(2048);
        assert_eq!(t.host.claims.len(), launches, "clock={time}");
        assert_eq!(t.row()["resume"]["round"], 0);
    }
    assert_eq!(
        t.host
            .lines
            .iter()
            .filter(|l| l.contains("event=resume-launch-failed "))
            .count(),
        3
    );
}

/// Revalidating an older pair cannot reset its attempt limit.
#[test]
fn attempt_limit_survives_admitting_a_different_round() {
    let mut t = Trial::new("opencode");
    t.host.fail_run = true;
    for now in [START, START + 60, START + 120] {
        t.host.now = now;
        t.tick(2048);
    }
    write(&t.rig, "lane-a.findings.0000000001.txt", "\0");
    write(
        &t.rig,
        "lane-a.findings.0000000002.head",
        &format!("{HEAD}\n"),
    );
    write(&t.rig, "lane-a.findings.0000000002.txt", "Another review");
    t.host.now += 60;
    t.tick(2048);
    assert_eq!(t.host.claims.len(), 4);
    assert_eq!(t.host.claims[3].round, 2);
    write(&t.rig, "lane-a.findings.0000000001.txt", PROMPT);
    t.host.now += 60;
    t.tick(2048);
    assert_eq!(t.host.claims.len(), 5);
    assert_eq!(t.host.claims[4].round, 2);
}

/// Runtime activity without user input cannot acknowledge a Codex prompt.
#[test]
fn startup_activity_without_prompt_acceptance_does_not_consume_the_round() {
    let mut t = Trial::new("codex");
    t.tick(2048);
    t.host.activity = Some(START + 3);
    t.host.now = START + 5;
    t.sidecar(&t.host.claims[0].id, false);
    t.tick(2048);
    assert_eq!(t.row()["resume"]["round"], 0);
    assert_eq!(t.host.claims.len(), 1);
}

/// Grace expiry reports an ambiguous launch and preserves eligibility for a late receipt.
#[test]
fn live_launcher_that_ignores_argv_does_not_consume_the_round_after_grace() {
    let mut t = Trial::new("codex");
    t.tick(2048);
    let id = t.host.claims[0].id.clone();
    t.host.procs.insert(91, 12);
    t.sidecar(&id, false);
    for time in [START + 59, START + 60, START + 600] {
        t.host.now = time;
        t.tick(2048);
        assert_eq!(t.row()["resume"]["round"], 0);
        assert_eq!(t.row()["resume"]["claim"]["id"], id);
        assert_eq!(t.host.claims.len(), 1);
        assert_eq!(
            t.host
                .lines
                .iter()
                .filter(|l| l.contains("event=resume-receipt-pending "))
                .count(),
            usize::from(time >= START + 60)
        );
    }
    t.user(PROMPT);
    t.tick(2048);
    assert_eq!(t.row()["resume"]["round"], 1);
}

/// A settled receipt repairs the running projection and permits a later stop in the same second.
#[test]
fn ack_after_writer_exited_keeps_identity_and_later_stop_records_gone() {
    let mut t = Trial::new("codex");
    t.host.lines.push(format!(
        "event=stop name=writer-0644 reason=done handle=the-thread stopped_ts={START} launch_ts=1000 sequence=1"
    ));
    t.tick(2048);
    let stale_marker = lane_copy(&t.rig);
    t.sidecar(&t.host.claims[0].id, true);
    t.user(PROMPT);
    t.tick(2048);
    let running = t.row();
    assert_eq!(running["state"], "running");
    assert_eq!(running["pid"], 91);
    assert_eq!(running["pid_start"], 12);
    assert!(running.get("stopped_ts").is_none());
    assert_eq!(lane_copy(&t.rig)["sequence"], 2);
    write(&t.rig, "lane-a.resume.json", &stale_marker.to_string());
    t.tick(2048);
    assert_eq!(lane_copy(&t.rig)["state"], "running");
    common::done(&t.rig, HEAD);
    let status = File::options()
        .write(true)
        .open(t.rig.cfg.pr_dir.join("lane-a.status"))
        .unwrap();
    status
        .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(START - 1)))
        .unwrap();
    assert_eq!(stop_done(&mut t.host, &t.rig.cfg, 0, None), 0);
    assert_eq!(
        t.row()["state"],
        "running",
        "old DONE cannot stop the resumed launch"
    );
    fs::write(
        common::pending(&t.rig),
        json!({
            "phase":"stopped","handle":"the-thread","launch_ts":1000,"launch_run":"run-a",
            "sequence":1,"stopped_ts":START
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(reap_idle(&mut t.host, &t.rig.cfg), 0);
    assert!(t.host.terminated.is_empty());
    assert_eq!(t.row()["resume"]["reason"], "idle");
    let stopped = lane_copy(&t.rig);
    assert_eq!(stopped["state"], "stopped");
    assert_eq!(stopped["host"], "fixture-host");
    assert_eq!(stopped["round"], 1);
    assert_eq!(stopped["sequence"], 3);
    assert_eq!(stopped["stopped_ts"], START);
    assert!(
        t.host.lines.iter().any(|line| {
            line.starts_with("event=stop ")
                && line.contains("reason=idle")
                && line.contains("sequence=3")
        }),
        "the stop after resume needs its own log identity"
    );
}

/// A live resumed writer needs current idle evidence at the configured age.
#[test]
fn live_resumed_writer_needs_fresh_turn_end_and_the_full_idle_age() {
    let mut t = Trial::new("opencode");
    t.tick(2048);
    t.host.procs.insert(91, 12);
    t.sidecar(&t.host.claims[0].id, false);
    t.tick(2048);
    let age = t.rig.cfg.idle_s;
    for (time, activity, ended, terminated) in [
        (START + age + 1, START - 1, true, false),
        (START + age + 1, START + 1, false, false),
        (START + age, START + 1, true, false),
        (START + age + 1, START + 1, true, true),
    ] {
        t.host.now = time;
        t.host.activity = Some(activity);
        t.host.turn_ended = Some(ended);
        assert_eq!(reap_idle(&mut t.host, &t.rig.cfg), 0);
        assert_eq!(!t.host.terminated.is_empty(), terminated);
    }
}

#[path = "resume/recovery.rs"]
mod recovery;
