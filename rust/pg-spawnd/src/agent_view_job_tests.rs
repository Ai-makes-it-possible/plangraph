use super::{fs, json, Computer, Sleeper};

const JOB: &str = "home/.claude/jobs/example/state.json";
const SESSION: &str = "01234567-1234-4321-abcd-0123456789ab";

/// The job keeps its work and wait when a live Claude process has no usable identity.
#[test]
fn unresolved_claude_process_keeps_the_job_unknown() {
    for (argv, entry) in [
        (&["claude"][..], None),
        (&["claude", "--resume", "by-name"][..], Some("invalid")),
        (
            &["claude"][..],
            Some(r#"{"procStart":"10000","sessionId":""}"#),
        ),
        (
            &["claude"][..],
            Some(r#"{"procStart":"9999","sessionId":"other"}"#),
        ),
        (&["claude", "--resume", SESSION, "--fork-session"][..], None),
    ] {
        let computer = Computer::new();
        computer.put(
            JOB,
            json!({"sessionId":SESSION,"state":"blocked","name":"queued work",
            "item_key":"example:BUILD-4"}),
        );
        computer.process(51, 1, 100, argv, "home/trees/build");
        if let Some(entry) = entry {
            computer.put("home/.claude/sessions/51.json", entry);
        }
        let rows = computer.rows();
        assert_eq!(rows.len(), 2, "{argv:?}: {rows:?}");
        let job = rows
            .iter()
            .find(|row| row["name"] == "queued work")
            .unwrap();
        assert_eq!(job["state"], "unknown");
        assert_eq!(job["item"], "example:BUILD-4");
        assert_eq!(job["wait"], "owner");
    }
}

/// A reused session or PID cannot make a dead worker's state belong to a hand-started agent.
#[test]
fn resumed_claude_process_does_not_revive_a_dead_worker() {
    for explicit in [false, true] {
        let computer = Computer::new();
        let resumed = Sleeper::new();
        let pid = resumed.0.id();
        let old_start = resumed.1 - 1;
        let argv: &[&str] = if explicit {
            &["claude", "--resume", SESSION]
        } else {
            &["claude"]
        };
        computer.started(pid, 1, resumed.1, argv, "home/trees/build");
        computer.put(
            JOB,
            json!({"sessionId":SESSION,"state":"blocked","name":"old work"}),
        );
        computer.put(
            "home/.claude/daemon/roster.json",
            json!({"workers":{"example":{
            "pid":pid,"procStart":old_start.to_string(),"sessionId":SESSION}}}),
        );
        if !explicit {
            computer.put(
                &format!("home/.claude/sessions/{pid}.json"),
                json!({"pid":pid,"procStart":resumed.1.to_string(),"sessionId":SESSION}),
            );
        }
        let rows = computer.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["name"], format!("claude-{pid}"));
        assert_eq!(rows[0]["started_by"], "hand");
        assert_eq!(rows[0]["state"], "running");
        assert_eq!(rows[0]["wait"], serde_json::Value::Null);
    }
}

/// A running Claude process keeps its job when the session registry has no usable entry.
#[test]
fn rosterless_claude_jobs_match_session_arguments_without_a_registry_entry() {
    let inline = format!("--resume={SESSION}");
    for (argv, corrupt) in [
        (&["claude", "--resume", SESSION][..], false),
        (&["claude", "--session-id", SESSION][..], true),
        (&["node", "claude.js", &inline][..], false),
    ] {
        let computer = Computer::new();
        computer.put(
            JOB,
            json!({"sessionId":SESSION,"state":"blocked","name":"queued work"}),
        );
        if corrupt {
            computer.put("home/.claude/sessions/51.json", "unreadable as JSON");
        }
        computer.process(51, 1, 100, argv, "home/trees/build");
        let rows = computer.rows();
        assert_eq!(rows.len(), 1, "{argv:?}");
        assert_eq!(rows[0]["name"], "queued work", "{argv:?}");
        assert_eq!(rows[0]["state"], "blocked", "{argv:?}");
        assert_eq!(rows[0]["wait"], "owner", "{argv:?}");
    }
}

/// A scan of a different session leaves the job unknown until its worker is identified.
#[test]
fn rosterless_claude_jobs_follow_process_evidence() {
    let computer = Computer::new();
    computer.put(
        JOB,
        json!({"sessionId":SESSION,"state":"blocked","name":"queued work"}),
    );
    computer.process(51, 1, 100, &["claude"], "home/trees/build");
    let entry = "home/.claude/sessions/51.json";
    computer.put(
        entry,
        json!({"pid":51,"procStart":"10000","sessionId":"other","status":"busy"}),
    );
    let rows = computer.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["started_by"], "hand");
    assert_eq!(rows[1]["state"], "unknown");

    computer.put(
        entry,
        json!({"pid":51,"procStart":"10000","sessionId":SESSION,"status":"busy"}),
    );
    let rows = computer.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "queued work");
    assert_eq!(rows[0]["state"], "blocked");

    computer.put(
        JOB,
        json!({"sessionId":SESSION,"state":"blocked","name":"queued work"}),
    );
    fs::remove_dir_all(computer.path("proc")).unwrap();
    let view = computer.view();
    let rows = view["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "queued work");
    assert_eq!(rows[0]["state"], "unknown");
    assert_eq!(view["failed_sources"][0]["source"], "processes");
}

/// A bad process entry cannot prove that a rosterless job has ended.
#[test]
fn an_incomplete_process_table_keeps_a_rosterless_claude_job_unknown() {
    let computer = Computer::new();
    computer.put(
        JOB,
        json!({"sessionId":SESSION,"state":"blocked","name":"queued work"}),
    );
    computer.put("proc/52/stat", "incomplete");
    let view = computer.view();
    assert_eq!(view["agents"].as_array().unwrap().len(), 1);
    assert_eq!(view["agents"][0]["state"], "unknown");
    assert_eq!(
        view["failed_sources"],
        json!([{"source":"processes","reason":"invalid"}])
    );
}

#[test]
fn a_terminal_job_without_worker_evidence_leaves_a_resume_by_hand() {
    let computer = Computer::new();
    computer.put(
        JOB,
        json!({"sessionId":SESSION,"state":"done","name":"finished"}),
    );
    computer.process(
        51,
        1,
        100,
        &["claude", "--resume", SESSION],
        "home/trees/build",
    );
    let rows = computer.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["started_by"], "hand", "{rows:?}");
}

#[test]
fn a_rosterless_job_with_a_different_recorded_pid_keeps_the_resume_separate() {
    let computer = Computer::new();
    computer.put(
        JOB,
        json!({"sessionId":SESSION,"state":"blocked","name":"job",
        "pid":52,"procStart":"10000"}),
    );
    computer.process(
        51,
        1,
        100,
        &["claude", "--resume", SESSION],
        "home/trees/manual",
    );
    computer.process(52, 1, 100, &["claude"], "home/trees/worker");
    let rows = computer.rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["started_by"], "hand", "{rows:?}");
    assert_eq!(rows[1]["folder"], "worker", "{rows:?}");
}

#[test]
fn an_inconclusive_roster_pid_does_not_hide_the_scanned_worker() {
    let computer = Computer::new();
    computer.put(
        JOB,
        json!({"sessionId":SESSION,"state":"working","name":"job"}),
    );
    computer.put(
        "home/.claude/daemon/roster.json",
        json!({"workers":{"example":{
        "pid":51,"procStart":"10000"}}}),
    );
    computer.process(51, 1, 100, &["claude"], "home/trees/worker");
    let rows = computer.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["name"], "job", "{rows:?}");
    assert_eq!(rows[0]["folder"], "worker", "{rows:?}");
}

#[test]
fn a_verified_roster_worker_owns_the_job_when_a_resume_shares_its_session() {
    let computer = Computer::new();
    let worker = Sleeper::new();
    let pid = worker.0.id();
    computer.put(
        JOB,
        json!({"sessionId":SESSION,"state":"blocked","name":"job"}),
    );
    computer.put(
        "home/.claude/daemon/roster.json",
        json!({"workers":{"example":{
        "pid":pid,"procStart":worker.1.to_string()}}}),
    );
    computer.process(
        51,
        1,
        100,
        &["claude", "--resume", SESSION],
        "home/trees/manual",
    );
    computer.started(pid, 1, worker.1, &["claude"], "home/trees/worker");
    let rows = computer.rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["started_by"], "hand", "{rows:?}");
    assert_eq!(rows[1]["folder"], "worker", "{rows:?}");
}

#[test]
fn a_live_pid_without_a_roster_start_leaves_a_helper_job_unknown() {
    for args in [
        &["claude", "--bg-spare"][..],
        &["claude", "--resume", "another-name"][..],
    ] {
        let computer = Computer::new();
        let worker = Sleeper::new();
        let pid = worker.0.id();
        computer.put(
            JOB,
            json!({"sessionId":SESSION,"state":"working","name":"job"}),
        );
        computer.put(
            "home/.claude/daemon/roster.json",
            json!({"workers":{"example":{"pid":pid}}}),
        );
        computer.started(pid, 1, worker.1, args, "home/trees/worker");
        let view = computer.view();
        assert_eq!(view["failed_sources"], json!([]), "{view}");
        let rows = view["agents"].as_array().unwrap();
        let job = rows.iter().find(|row| row["name"] == "job").unwrap();
        assert_eq!(job["state"], "unknown", "{view}");
    }
}

#[test]
fn the_job_with_worker_evidence_wins_in_either_folder_order() {
    for old_state in ["done", "blocked"] {
        for current_first in [false, true] {
            let computer = Computer::new();
            computer.process(
                51,
                1,
                100,
                &["claude", "--resume", SESSION],
                "home/trees/worker",
            );
            let old = json!({"sessionId":SESSION,"state":old_state,"name":"old"});
            let current = json!({"sessionId":SESSION,"state":"working","name":"current",
                "pid":51,"procStart":"10000"});
            let records = if current_first {
                [current, old]
            } else {
                [old, current]
            };
            for (folder, record) in ["first", "second"].into_iter().zip(records) {
                computer.put(&format!("home/.claude/jobs/{folder}/state.json"), record);
            }
            let rows = computer.rows();
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert_eq!(rows[0]["name"], "current", "{rows:?}");
            assert_eq!(rows[0]["state"], "working", "{rows:?}");
        }
    }
}

#[test]
fn a_job_written_after_the_scan_is_not_ended_by_an_older_pid_observation() {
    let computer = Computer::new();
    computer.process(51, 1, 100, &["claude"], "home/trees/worker");
    let home = computer.path("home");
    let scan = super::scan(&computer.path("proc"), &home);
    computer.put(
        JOB,
        json!({"sessionId":SESSION,"state":"working","name":"new job",
        "pid":51,"procStart":"9999"}),
    );
    let view = super::local(
        &home,
        &computer.path("state"),
        super::HERE,
        super::NOW,
        Some(scan),
    );
    let rows = view["agents"].as_array().unwrap();
    let job = rows.iter().find(|row| row["name"] == "new job").unwrap();
    assert_eq!(job["state"], "unknown", "{view}");
}

#[test]
fn a_verified_pid_omitted_from_the_agent_scan_leaves_its_job_unknown() {
    let computer = Computer::new();
    let worker = Sleeper::new();
    let pid = worker.0.id();
    computer.put(
        JOB,
        json!({"sessionId":SESSION,"state":"working","name":"job"}),
    );
    computer.put(
        "home/.claude/daemon/roster.json",
        json!({"workers":{"example":{
        "pid":pid,"procStart":worker.1.to_string()}}}),
    );
    let rows = computer.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["state"], "unknown", "{rows:?}");
    fs::remove_dir_all(computer.path("proc")).unwrap();
    let rows = computer.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["state"], "unknown", "{rows:?}");
}
