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
    let stat = fs::read_to_string("/proc/self/stat").unwrap_or_default();
    pg_worker_core::session_live::start_time_of(&stat).unwrap_or_default()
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
        json!({"session_name": name, "parent": "build-l1", "cwd": format!("/work/{name}")});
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
fn a_child_that_only_the_index_lists_and_an_unreadable_session_list_are_carried() {
    let home = Home::new();
    home.write("routing/launch/children/build-l1.txt", "writer-0009\n");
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
        ("run-abcdef0011", "running", "build-l1-0002"),
        ("run-abcdef0022", "queued", "build-l1"),
        ("run-abcdef0033", "completed", "build-l1"),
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
}

#[test]
fn a_card_written_while_an_in_session_subagent_runs_is_refused() {
    let home = Home::new();
    home.write(
        "routing/launch/sessions/build-l1-0002.json",
        &json!({"session_name": "build-l1-0002", "job_id": "0a1b2c3d"}).to_string(),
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
        .args(["resume-digest", "--role", "build-l1", "--tree"])
        .arg(home.root.path())
        .env("XDG_STATE_HOME", home.path("xdg-state"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let page = String::from_utf8_lossy(&out.stdout);
    assert!(page.contains("== Children of build-l1: 2"), "{page}");
    for name in ["writer-0001", "writer-0002"] {
        assert!(
            page.contains(&format!("session {name} worktree /work/{name}"))
                && page.contains(&format!("{name}.status last: {name} at step 3")),
            "{page}"
        );
    }
}
