//! `handoff-check` requires every live child of the card's role in `## In flight` and no
//! running in-session subagent; `plangraph resume-digest` lists the carried children.
#![cfg(unix)]

#[path = "support/handoff_card.rs"]
mod handoff_card;

use handoff_card::{card, Home};
use serde_json::{json, Value};
use std::fs;

/// A program on the fixture's PATH.
fn program(home: &Home, relative: &str, body: &str) {
    home.program(relative, &format!("#!/bin/sh\n{body}\n"));
}

/// The start time of this test process, which stands for every running session.
fn own_start() -> String {
    // Field 22, counted from the line's start: the test binary's name holds no space.
    let stat = fs::read_to_string("/proc/self/stat").unwrap_or_default();
    stat.split_whitespace()
        .nth(21)
        .unwrap_or_default()
        .to_owned()
}

/// `claude agents --json` lists these sessions, each with a running daemon worker.
fn live_sessions(home: &Home, names: &[&str]) {
    let rows: Vec<Value> = names
        .iter()
        .map(|name| json!({"name": name, "id": name, "state": "working", "sessionId": name}))
        .collect();
    home.write("agents.json", &json!(rows).to_string());
    let workers: serde_json::Map<String, Value> = names
        .iter()
        .map(|name| {
            (
                (*name).to_owned(),
                json!({"pid": std::process::id(), "procStart": own_start()}),
            )
        })
        .collect();
    home.write(
        "claude/daemon/roster.json",
        &json!({"workers": workers}).to_string(),
    );
    program(
        home,
        "bin/claude",
        &format!("/bin/cat '{}'", home.path("agents.json").display()),
    );
}

/// The launch record of one session, as `pg-spawnd session --parent` writes it.
fn launched(home: &Home, name: &str, extra: Value) {
    let mut record =
        json!({"session_name": name, "parent": "builder", "cwd": format!("/work/{name}")});
    record
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    home.write(
        &format!("routing/launch/sessions/{name}.json"),
        &record.to_string(),
    );
}

fn two_writers(home: &Home) {
    for name in ["writer-0001", "writer-0002"] {
        let brief = home.write(&format!("{name}.brief.md"), "brief\n");
        home.write(
            &format!("{name}.status"),
            &format!("started\n{name} at step 3\n"),
        );
        launched(home, name, json!({"prompt_file": brief}));
    }
    live_sessions(home, &["writer-0001", "writer-0002"]);
}

fn flight(home: &Home, lines: &str) -> (i32, String) {
    home.check_card(&card(&[("In flight", lines)]))
}

#[test]
fn a_card_that_omits_a_live_child_of_the_same_role_is_refused() {
    let home = Home::new();
    two_writers(&home);
    let (code, out) = flight(&home, "- FIXTURE-ITEM writer-0001 since 03:10Z");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("omits live child session writer-0002")
            && out.contains("/work/writer-0002")
            && out.contains("writer-0002.status")
            && out.contains("last: writer-0002 at step 3"),
        "{out}"
    );
    assert!(!out.contains("child session writer-0001"), "{out}");
    let (code, out) = flight(&home, "- FIXTURE-ITEM writer-0001 and writer-0002.");
    assert_eq!(code, 0, "{out}");
    // A directory of a log path is not an entry for the child.
    home.write("writer-0002/run.log", "step 3\n");
    let log = home.path("writer-0002/run.log");
    let line = format!("- FIXTURE-ITEM writer-0001 log {}", log.display());
    let (code, out) = flight(&home, &line);
    assert!(
        code == 1 && out.contains("child session writer-0002"),
        "{out}"
    );
    // A longer name is another session.
    let (code, out) = flight(&home, "- FIXTURE-ITEM writer-00011 writer-0002");
    assert_eq!(code, 1, "{out}");
}

#[test]
fn finished_children_and_other_parents_are_not_required() {
    let home = Home::new();
    two_writers(&home);
    launched(&home, "writer-0003", json!({"parent": "other-role"}));
    live_sessions(&home, &["writer-0002", "writer-0003"]);
    let (code, out) = flight(&home, "- FIXTURE-ITEM writer-0002");
    assert_eq!(code, 0, "{out}");
}

#[test]
fn index_only_child_is_carried() {
    let home = Home::new();
    home.write("routing/launch/children/builder.txt", "writer-0009\n");
    program(&home, "bin/claude", "exit 1");
    let (code, out) = flight(&home, "- none");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("writer-0009") && out.contains("liveness unknown"),
        "{out}"
    );
}

#[test]
fn a_live_spawner_run_of_the_role_is_required_by_id_or_unique_prefix() {
    let home = Home::new();
    for (id, status, parent) in [
        ("run-abcdef0011", "running", "builder-0002"),
        ("run-abcdef0022", "queued", "builder"),
        ("run-abcdef0033", "completed", "builder"),
        ("run-abcdef0044", "running", "other-role-0001"),
    ] {
        home.write(
            &format!("spawn/runs/{id}/record.json"),
            &json!({"run_id": id, "status": status, "parent_session": parent}).to_string(),
        );
    }
    let (code, out) = flight(&home, "- FIXTURE-ITEM run-abcdef00");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("run run-abcdef0011") && out.contains("run run-abcdef0022"),
        "{out}"
    );
    assert!(
        !out.contains("run-abcdef0033") && !out.contains("run-abcdef0044"),
        "{out}"
    );
    let (code, out) = flight(&home, "- FIXTURE-ITEM run-abcdef0011 run-abcdef0022");
    assert_eq!(code, 0, "{out}");
    // Eight characters that no other live run shares are enough.
    let id = "run-0123456789";
    home.write(
        &format!("spawn/runs/{id}/record.json"),
        &json!({"run_id": id, "status": "running", "parent_session": "builder"}).to_string(),
    );
    let (code, out) = flight(&home, "- run-abcdef0011 run-abcdef0022 01234567");
    assert_eq!(code, 0, "{out}");
    // A record that cannot be read may be a child of this role.
    home.write("spawn/runs/run-fedcba9876/record.json", "{\"run_id\": ");
    let (code, out) = flight(&home, "- run-abcdef0011 run-abcdef0022 01234567");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("spawner records cannot be read") && out.contains("run-fedcba9876"),
        "{out}"
    );
}

/// The successor step asks only about children and subagents before it retires a session.
#[test]
fn the_cutover_check_looks_at_children_alone() {
    let home = Home::new();
    two_writers(&home);
    let check = |lines: &str| {
        let text = card(&[("In flight", lines)]);
        let path = home.write("handoff.card.md", &text);
        home.check(&["--children", path.to_str().unwrap()])
    };
    let (code, out) = check("- writer-0001 pid 999999999");
    assert!(code == 1 && out.contains("writer-0002"), "{out}");
    let (code, out) = check("- writer-0001 writer-0002 pid 999999999");
    assert_eq!((code, out.as_str()), (0, ""));
}

/// A roster that is there and cannot be understood proves no child finished.
#[test]
fn a_roster_that_cannot_be_read_leaves_the_children_unknown() {
    let home = Home::new();
    two_writers(&home);
    home.write("claude/daemon/roster.json", "[1]");
    let (code, out) = flight(&home, "- none");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("writer-0001") && out.contains("liveness unknown"),
        "{out}"
    );
}

/// An exited process that its parent has not reaped is over.
#[test]
fn a_run_whose_process_is_a_zombie_is_not_a_live_child() {
    let home = Home::new();
    let mut child = std::process::Command::new("/bin/true").spawn().unwrap();
    let pid = child.id();
    let stat = || fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    while !stat().contains(") Z") {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let start: u64 = stat().split_whitespace().nth(21).unwrap().parse().unwrap();
    home.write(
        "spawn/runs/run-abcdef0055/record.json",
        &json!({"run_id": "run-abcdef0055", "status": "running", "parent_session": "builder",
            "pid": pid, "pid_start": start})
        .to_string(),
    );
    let (code, out) = flight(&home, "- none");
    child.wait().unwrap();
    assert_eq!(code, 0, "{out}");
}

#[test]
fn running_subagent_refuses_card() {
    let home = Home::new();
    home.write(
        "routing/launch/sessions/builder-0002.json",
        &json!({"session_name": "builder-0002", "job_id": "0a1b2c3d"}).to_string(),
    );
    let state =
        |tasks: u64, kind: &str| json!({"inFlight": {"tasks": tasks, "kinds": [kind]}}).to_string();
    home.write("claude/jobs/0a1b2c3d/state.json", &state(1, "local_agent"));
    let (code, out) = flight(&home, "- none");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("in-session subagent running (local_agent)"),
        "{out}"
    );
    // What cannot be read is not taken for "no subagent".
    for unclear in [r#"{"inFlight": {"tasks": 2}}"#, "{\"inFlight\": "] {
        home.write("claude/jobs/0a1b2c3d/state.json", unclear);
        let (code, out) = flight(&home, "- none");
        assert!(
            code == 1 && out.contains("cannot tell whether an in-session subagent runs"),
            "{unclear}: {out}"
        );
    }
    for quiet in [state(0, "local_agent"), state(1, "local_bash")] {
        home.write("claude/jobs/0a1b2c3d/state.json", &quiet);
        let (code, out) = flight(&home, "- none");
        assert_eq!(code, 0, "{quiet}: {out}");
    }
}

#[test]
fn a_child_on_another_computer_is_listed_and_its_status_read_there() {
    let home = Home::new();
    let entry = |id: &str, transport: &str| {
        json!({"id": id, "aliases": [], "os": "linux", "transport": transport,
            "state_dir": home.path("state"),
            "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1,
                     "max_sessions": 1, "mem_floor_mb": 1},
            "warmup": {"warmup_s": 1, "ramp_mb": {}},
            "session_mb": 1, "roles": ["implement"],
            "repos": {"plangraph": {"root": home.path("repo"),
                "worktrees_root": home.path("lanes"), "remote": "origin",
                "import_roots": [], "cache_env": {}}}})
    };
    home.write(
        "home/.config/plangraph/hosts.json",
        &json!({"version": 1, "self": "herebox",
            "hosts": [entry("herebox", "local"), entry("farbox", "ssh")]})
        .to_string(),
    );
    launched(
        &home,
        "writer-0004",
        json!({"host": "farbox", "status_file": "~/writer.status"}),
    );
    home.write("far/writer.status", "far step 7\n");
    home.write(
        "far/agents.json",
        &json!([{"name": "writer-0004", "status": "busy", "pid": std::process::id()}]).to_string(),
    );
    program(
        &home,
        "far/.local/bin/claude",
        "exec /bin/cat \"$HOME/agents.json\"",
    );
    program(
        &home,
        "bin/ssh",
        &format!(
            "HOME='{}' PATH=\"/usr/bin:/bin\" exec /bin/sh -s",
            home.path("far").display()
        ),
    );
    let (code, out) = flight(&home, "- none");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("writer-0004") && out.contains("last: far step 7"),
        "{out}"
    );
    assert!(!out.contains("liveness unknown"), "{out}");
    // A prompt file of this computer names no status file on the other one.
    let brief = home.write("here.brief.md", "brief\n");
    launched(
        &home,
        "writer-0004",
        json!({"host": "farbox", "prompt_file": brief}),
    );
    let (code, out) = flight(&home, "- none");
    assert!(code == 1 && out.contains("status file -, last: -"), "{out}");
    program(&home, "bin/ssh", "exit 255");
    let (code, out) = flight(&home, "- none");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("liveness unknown"), "{out}");
}

#[test]
fn the_resume_digest_of_the_successor_lists_the_carried_children() {
    let home = Home::new();
    two_writers(&home);
    let out = home
        .command(env!("CARGO_BIN_EXE_plangraph"))
        .args(["resume-digest", "--role", "builder", "--tree"])
        .arg(home.root.path())
        .env("XDG_STATE_HOME", home.path("xdg-state"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let page = String::from_utf8_lossy(&out.stdout);
    assert!(page.contains("== Children of builder: 2"), "{page}");
    for name in ["writer-0001", "writer-0002"] {
        assert!(
            page.contains(&format!("session {name} worktree /work/{name}"))
                && page.contains(&format!("{name}.status last: {name} at step 3")),
            "{page}"
        );
    }
}

#[test]
fn the_digest_says_when_a_status_file_is_not_available() {
    let home = Home::new();
    launched(&home, "writer-0007", json!({}));
    live_sessions(&home, &["writer-0007"]);
    let out = home
        .command(env!("CARGO_BIN_EXE_plangraph"))
        .args(["resume-digest", "--role", "builder", "--tree"])
        .arg(home.root.path())
        .env("XDG_STATE_HOME", home.path("xdg-state"))
        .output()
        .unwrap();
    let page = String::from_utf8_lossy(&out.stdout);
    assert!(
        page.contains("session writer-0007 worktree /work/writer-0007 status - last: -"),
        "{page}"
    );
}
