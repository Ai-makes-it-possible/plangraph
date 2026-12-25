//! The In flight list against the runs and sessions of the card's session, here and elsewhere.
use super::{Fixture, CHILD, SID};
use serde_json::{json, Value};
use std::fs;

fn flight(id: &str) -> String {
    format!("- DEMO-RUN {id} since 09:00Z next check 10:30Z")
}

fn run_record(f: &Fixture, id: &str, record: Value) {
    let mut record = record;
    record["run_id"] = json!(id);
    f.write(
        &format!(".local/state/plangraph/runs/{id}/record.json"),
        &record.to_string(),
    );
}

#[test]
fn in_flight_lists_every_live_run_and_nothing_that_ended() {
    let f = Fixture::new();
    let id = "run-0123456789abcdef";
    run_record(
        &f,
        id,
        json!({"status":"running","parent_session":"routing-0001"}),
    );
    run_record(
        &f,
        "run-fedcba9876543210",
        json!({"status":"completed","parent_session":"routing-0001"}),
    );
    run_record(
        &f,
        "run-aaaaaaaaaaaaaaaa",
        json!({"status":"running","parent_session":"someone-0009"}),
    );
    f.card("a.card.md", "- none", "- none");
    let (code, out, _) = f.run(&["a.card.md"]);
    assert_eq!(code, 1);
    assert_eq!(out, format!("live child {id} is not listed in In flight\n"));
    for listed in [id, "run-0123"] {
        f.card("a.card.md", "- none", &flight(listed));
        assert_eq!(f.run(&["a.card.md"]).0, 0, "{listed}");
    }
    for (listed, reason) in [
        ("run-fedcba9876543210", "has ended"),
        ("pid:999999999", "is not running"),
    ] {
        let rows = format!("{}\n{}", flight(id), flight(listed));
        f.card("a.card.md", "- none", &rows);
        let (code, out, _) = f.run(&["a.card.md"]);
        assert_eq!(code, 1, "{listed}");
        assert!(out.contains(reason), "{out}");
    }
    let own = format!("pid:{}", std::process::id());
    f.card(
        "a.card.md",
        "- none",
        &format!("{}\n{}", flight(id), flight(&own)),
    );
    assert_eq!(f.run(&["a.card.md"]).0, 0);
    f.write(
        ".local/state/plangraph/runs/run-bbbbbbbbbbbbbbbb/record.json",
        "{",
    );
    let (code, out, _) = f.run(&["a.card.md"]);
    assert_eq!(code, 1);
    assert!(out.contains("unreadable record"), "{out}");
}

fn session_record(f: &Fixture, name: &str, record: Value) {
    f.write(
        &format!(".local/state/routing/launch/sessions/{name}.json"),
        &record.to_string(),
    );
}

#[test]
fn local_child_sessions_are_judged_by_the_session_list() {
    let f = Fixture::new();
    session_record(
        &f,
        "writer-0002",
        json!({"parent":"routing","session_id":CHILD}),
    );
    session_record(&f, "routing-0001", json!({"parent":null,"session_id":SID}));
    f.card("a.card.md", "- none", "- none");
    // Not in the list: the child is over and need not be named; naming it is stale.
    assert_eq!(f.run(&["a.card.md"]).0, 0);
    f.card("a.card.md", "- none", &flight("writer-0002"));
    let (code, out, _) = f.run(&["a.card.md"]);
    assert_eq!(code, 1);
    assert!(out.contains("writer-0002, which has ended"), "{out}");

    let row =
        json!([{"name":"writer-0002","sessionId":CHILD,"status":"idle","pid":std::process::id()}]);
    f.write("agents.json", &row.to_string());
    assert_eq!(f.run(&["a.card.md"]).0, 0);
    f.card("a.card.md", "- none", "- none");
    let (code, out, _) = f.run(&["a.card.md"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("live child writer-0002 is not listed"),
        "{out}"
    );

    f.program("claude", "exit 3");
    let (code, out, _) = f.run(&["a.card.md"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("cannot tell whether writer-0002 runs"),
        "{out}"
    );
}

#[test]
fn remote_child_sessions_come_from_the_registered_host() {
    let f = Fixture::new();
    session_record(
        &f,
        "writer-0002",
        json!({"parent":"routing","session_id":CHILD,"host":"workstation"}),
    );
    let registry = include_str!("../../../../docs/schemas/examples/hosts.example.json");
    f.card("a.card.md", "- none", "- none");
    // No registry: the host is unknown, which is said and is no success for the child.
    let (code, _, err) = f.run(&["a.card.md"]);
    assert_eq!(code, 0);
    assert!(
        err.contains("coverage unknown: writer-0002 on workstation: it is not a registered host"),
        "{err}"
    );

    f.write(".config/plangraph/hosts.json", registry);
    f.program("ssh", "exit 255");
    let (code, _, err) = f.run(&["a.card.md"]);
    assert_eq!(code, 0);
    assert!(err.contains("it cannot be reached"), "{err}");

    let view = json!({"hosts":[{"host":"workstation","readable":true,"failed_sources":[],
        "agents":[{"name":"writer-0002","state":"running"}]}]});
    f.write("view.json", &view.to_string());
    f.program(
        "ssh",
        "echo \"$@\" > \"$HOME/ssh.args\"; cat \"$HOME/view.json\"",
    );
    let (code, out, _) = f.run(&["a.card.md"]);
    assert_eq!(code, 1);
    assert!(
        out.contains("live child writer-0002 is not listed"),
        "{out}"
    );
    let args = fs::read_to_string(f.path("ssh.args")).unwrap();
    assert!(
        args.ends_with("worker.example.invalid pg-spawnd agents-view --json --local\n"),
        "{args}"
    );

    let empty =
        json!({"hosts":[{"host":"workstation","readable":true,"failed_sources":[],"agents":[]}]});
    f.write("view.json", &empty.to_string());
    f.card("a.card.md", "- none", &flight("writer-0002"));
    let (code, out, _) = f.run(&["a.card.md"]);
    assert_eq!(code, 1);
    assert!(out.contains("has ended"), "{out}");
}
