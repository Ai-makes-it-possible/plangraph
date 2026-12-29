use super::{local, scan, Computer, Sleeper, HERE, NOW};
use serde_json::{json, Value};
use std::fs;

const JOB: &str = "home/.claude/jobs/first/state.json";
const ROSTER: &str = "home/.claude/daemon/roster.json";

/// Each job takes only its worker's details, even when its session is shared.
#[test]
fn two_jobs_of_one_session_use_their_own_workers() {
    let computer = Computer::new();
    let first = Sleeper::new();
    let second = Sleeper::new();
    let (one, two) = (first.0.id(), second.0.id());
    let second_scan = second.1 + 1;
    computer.put(
        JOB,
        json!({"sessionId":"shared","state":"working","name":"first",
        "pid":one,"procStart":(first.1 + 1).to_string()}),
    );
    computer.put(
        "home/.claude/jobs/second/state.json",
        json!({
            "sessionId":"shared","state":"blocked","name":"second","pid":two,"procStart":second_scan.to_string()
        }),
    );
    computer.put(
        ROSTER,
        json!({"workers":{
            "first":{"pid":one,"procStart":first.1.to_string()},
            "second":{"pid":two,"procStart":second.1.to_string()}
        }}),
    );
    for (pid, start, folder, model) in [
        (one, first.1, "one", "model-a"),
        (two, second_scan, "two", "model-b"),
    ] {
        computer.started(
            pid,
            1,
            start,
            &["claude", "--model", model],
            &format!("home/trees/{folder}"),
        );
        computer.put(
            &format!("home/.claude/sessions/{pid}.json"),
            json!({"procStart":start.to_string(),"sessionId":"shared"}),
        );
    }
    let rows = computer.rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    for (row, name, folder, state, model) in [
        (&rows[0], "first", "one", "working", "model-a"),
        (&rows[1], "second", "two", "blocked", "model-b"),
    ] {
        assert_eq!(row["name"], name);
        assert_eq!(row["folder"], folder);
        assert_eq!(row["model"], model);
        assert_eq!(row["state"], state);
        assert_eq!(row["started_by"], "claude");
    }
    assert_ne!(rows[0]["id"], rows[1]["id"]);
}

/// An exact match for a finished job leaves a manual resume of its session on its own row.
#[test]
fn a_matched_job_creates_no_session_claim_for_a_manual_resume() {
    let computer = Computer::new();
    let job = json!({"state":"done","sessionId":"shared","pid":51,"procStart":"10000"});
    computer.put(JOB, job);
    computer.process(51, 1, 100, &["claude"], "home/trees/worker");
    computer.process(52, 1, 100, &["claude"], "home/trees/manual");
    let session = json!({"sessionId":"shared","procStart":"10000"});
    computer.put("home/.claude/sessions/52.json", session);
    let rows = computer.rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["started_by"], "hand");
    assert_eq!(rows[0]["folder"], "manual");
    assert_eq!(rows[1]["state"], "waiting");
    assert_eq!(rows[1]["folder"], "worker");
}

/// A rosterless job needs both parts of its own identity to attach a worker.
#[test]
fn a_job_without_a_roster_matches_only_its_recorded_process() {
    for (pid, start, matches) in [
        (51, "10000", true),
        (51, "9999", false),
        (52, "10000", false),
    ] {
        let computer = Computer::new();
        computer.put(
            JOB,
            json!({"state":"working","name":"job","pid":pid,"procStart":start}),
        );
        computer.process(
            51,
            1,
            100,
            &["claude", "--resume", "job"],
            "home/trees/worker",
        );
        let rows = computer.rows();
        if matches {
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert_eq!(rows[0]["name"], "job");
            assert_eq!(rows[0]["folder"], "worker");
            assert_eq!(rows[0]["started_by"], "claude");
        } else {
            assert_eq!(rows.len(), 2, "{rows:?}");
            assert_eq!(rows[0]["started_by"], "hand");
            assert_eq!(rows[1]["name"], "job");
            assert_eq!(rows[1]["state"], "unknown");
            assert_eq!(rows[1]["folder"], Value::Null);
        }
    }
}

/// A finished job with a live roster worker already waits on main. Its process now fills the row.
#[test]
fn a_finished_job_with_a_matching_worker_still_waits() {
    let computer = Computer::new();
    let sleeper = Sleeper::new();
    let pid = sleeper.0.id();
    computer.put(JOB, json!({"state":"done","name":"job"}));
    computer.put(
        ROSTER,
        json!({"workers":{"first":{"pid":pid,"procStart":sleeper.1.to_string()}}}),
    );
    computer.started(pid, 1, sleeper.1, &["claude"], "home/trees/worker");
    let rows = computer.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["name"], "job");
    assert_eq!(rows[0]["state"], "waiting");
    assert_eq!(rows[0]["folder"], "worker");
}

/// A failed scan and an unreadable worker leave the same rows as collection without a scan.
#[test]
fn a_failed_scan_or_an_unreadable_worker_keeps_the_original_rows() {
    let computer = Computer::new();
    let sleeper = Sleeper::new();
    let pid = sleeper.0.id();
    computer.put(
        JOB,
        json!({"state":"done","name":"job","sessionId":"shared"}),
    );
    computer.put(
        ROSTER,
        json!({"workers":{"first":{"pid":pid,"procStart":sleeper.1.to_string()}}}),
    );
    computer.put(
        "state/runs/run-a/record.json",
        json!({"run_id":"run-a","session_id":"shared"}),
    );
    let home = computer.path("home");
    let state = computer.path("state");
    let baseline = local(&home, &state, HERE, NOW, None);
    assert_eq!(baseline["agents"].as_array().unwrap().len(), 1);
    assert_eq!(baseline["agents"][0]["name"], "run-a");
    assert_eq!(baseline["agents"][0]["state"], "waiting");
    let failed = scan(&computer.path("missing"), &home);
    let view = local(&home, &state, HERE, NOW, Some(failed));
    assert_eq!(view["agents"], baseline["agents"]);
    assert_eq!(
        view["failed_sources"],
        json!([{"source":"processes","reason":"missing"}])
    );

    computer.started(pid, 1, sleeper.1, &["claude"], "home/trees/worker");
    fs::remove_file(computer.path(&format!("proc/{pid}/cmdline"))).unwrap();
    assert_eq!(computer.view()["agents"], baseline["agents"]);
}
