//! A branch that moves during a pass or a report holds only its own project's closes.
use super::fixture::{fixture, git, home, item, keys, land, Pass};
use super::{daemon_pages, interpreter_with, Python};
use serde_json::{json, Value};
use std::path::Path;

const MOVED: &str = "merge_index_tip_changed";

/// Two registered repositories: `plangraph` delivers HERE, the peer `demo` delivers THERE.
struct Repos {
    home: tempfile::TempDir,
    peer: tempfile::TempDir,
}

impl Repos {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let peer = tempfile::tempdir().unwrap();
        fixture(
            home.path(),
            &[
                ("src/here.rs", "Plan-Item: plangraph:HERE"),
                ("src/both.rs", "Plan-Item: plangraph:BOTH"),
            ],
        );
        fixture(
            peer.path(),
            &[
                ("src/there.rs", "Plan-Item: plangraph:THERE"),
                ("src/both.rs", "Plan-Item: plangraph:BOTH"),
            ],
        );
        Self { home, peer }
    }

    fn pass<'py>(&self, py: &'py Python, names: &[&str]) -> Pass<'py> {
        let settings = |path: &Path| json!({"path":path, "allow_plain_merge_landing":true});
        let repos = json!({
            "plangraph":settings(self.home.path()), "demo":settings(self.peer.path())
        });
        let items = names.iter().map(|name| item(name, "open")).collect();
        Pass::over(py, self.home.path(), &repos, items)
    }
}

/// A private home, and the CLI of this test run for the close's subprocesses.
fn child(command: &mut std::process::Command) -> tempfile::TempDir {
    let cli = crate::test_python::cargo_binary("plangraph").expect("build the plangraph CLI first");
    command.env("PG_KEEPER_POLICY_BIN", std::path::absolute(cli).unwrap());
    home(command)
}

/// Another push reaches the default branch of `repo`.
fn push(repo: &Path) {
    git(
        repo,
        &["commit", "--allow-empty", "-qm", "pushed meanwhile"],
    );
}

/// One applying page whose indexes were built before `repo` moved.
fn apply_after_push(pass: &Pass<'_>, repo: &Path) -> Value {
    let session = pass.session();
    pass.warm_also("demo");
    push(repo);
    let py = session.py;
    daemon_pages::apply_committed(
        &session,
        None,
        &pass.harness.principal,
        &py.dict().unwrap(),
        &session.none,
        &session.none,
    )
    .unwrap()
    .decode_json()
    .unwrap()
}

/// One applying page over indexes that are current.
fn apply(pass: &Pass<'_>) -> Value {
    let session = pass.session();
    pass.warm_also("demo");
    let py = session.py;
    daemon_pages::apply_committed(
        &session,
        None,
        &pass.harness.principal,
        &py.dict().unwrap(),
        &session.none,
        &session.none,
    )
    .unwrap()
    .decode_json()
    .unwrap()
}

fn reason(report: &Value, key: &str) -> String {
    report["listed"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == key)
        .unwrap_or_else(|| panic!("{key} is not listed: {report}"))["reason"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn landed(pass: &Pass<'_>) -> Vec<String> {
    pass.landed().into_iter().map(|(key, _)| key).collect()
}

/// The peer moves: the other project closes in the same pass, the peer's item in the next.
#[test]
fn a_moved_peer_holds_only_its_own_items() {
    let Some(py) = interpreter_with(
        module_path!(),
        "a_moved_peer_holds_only_its_own_items",
        child,
    ) else {
        return;
    };
    let repos = Repos::new();
    let pass = repos.pass(&py, &["HERE", "THERE"]);

    let first = apply_after_push(&pass, repos.peer.path());
    assert_eq!(keys(&first, "closed"), ["plangraph:HERE"], "{first}");
    assert_eq!(first["scan_errors"], json!({"demo":MOVED}), "{first}");
    assert_eq!(
        reason(&first, "plangraph:THERE"),
        format!("evidence_unverified: {MOVED}: demo"),
        "{first}"
    );
    assert_eq!(landed(&pass), ["plangraph:HERE"]);

    let next = repos.pass(&py, &["THERE"]);
    let second = apply(&next);
    assert_eq!(keys(&second, "closed"), ["plangraph:THERE"], "{second}");
    assert_eq!(second["scan_errors"], json!({}), "{second}");
}

/// The Keeper's own branch moves: the peer's item closes, its own items wait.
#[test]
fn a_moved_home_project_does_not_stop_the_peer() {
    let Some(py) = interpreter_with(
        module_path!(),
        "a_moved_home_project_does_not_stop_the_peer",
        child,
    ) else {
        return;
    };
    let repos = Repos::new();
    let pass = repos.pass(&py, &["HERE", "THERE"]);

    let first = apply_after_push(&pass, repos.home.path());
    assert_eq!(keys(&first, "closed"), ["plangraph:THERE"], "{first}");
    assert_eq!(first["scan_errors"], json!({"plangraph":MOVED}), "{first}");
    assert_eq!(
        reason(&first, "plangraph:HERE"),
        format!("evidence_unverified: {MOVED}: plangraph"),
        "{first}"
    );
    assert_eq!(landed(&pass), ["plangraph:THERE"]);
}

/// What the moved index already holds still counts against an ambiguous item.
#[test]
fn a_moved_peer_still_makes_a_shared_key_ambiguous() {
    let Some(py) = interpreter_with(
        module_path!(),
        "a_moved_peer_still_makes_a_shared_key_ambiguous",
        child,
    ) else {
        return;
    };
    let repos = Repos::new();
    let pass = repos.pass(&py, &["BOTH"]);

    let report = apply_after_push(&pass, repos.peer.path());
    assert!(keys(&report, "closed").is_empty(), "{report}");
    assert!(
        reason(&report, "plangraph:BOTH").contains("merge_repo_ambiguous"),
        "{report}"
    );
    assert!(landed(&pass).is_empty());
}

/// A commit the index never read closes nothing, whether or not the branch then moved.
#[test]
fn a_delivery_pushed_after_the_index_waits_for_the_next_pass() {
    let Some(py) = interpreter_with(
        module_path!(),
        "a_delivery_pushed_after_the_index_waits_for_the_next_pass",
        child,
    ) else {
        return;
    };
    let repos = Repos::new();
    let pass = repos.pass(&py, &["HERE", "LATE"]);
    let session = pass.session();
    pass.warm_also("demo");
    land(
        repos.home.path(),
        9,
        "src/late.rs",
        "Plan-Item: plangraph:LATE",
    );
    let dict = py.dict().unwrap();
    let report: Value = daemon_pages::apply_committed(
        &session,
        None,
        &pass.harness.principal,
        &dict,
        &session.none,
        &session.none,
    )
    .unwrap()
    .decode_json()
    .unwrap();
    assert!(keys(&report, "closed").is_empty(), "{report}");
    assert!(landed(&pass).is_empty(), "{report}");
    assert_eq!(
        report["scan_errors"],
        json!({"plangraph":MOVED}),
        "{report}"
    );
}

/// The hourly report reads a moved project at its indexed commit, counts and names it.
#[test]
fn the_watch_report_counts_a_moved_project_at_its_indexed_commit() {
    let Some(py) = interpreter_with(
        module_path!(),
        "the_watch_report_counts_a_moved_project_at_its_indexed_commit",
        child,
    ) else {
        return;
    };
    let repos = Repos::new();
    let mut pass = repos.pass(&py, &["HERE", "THERE"]);
    pass.harness.watched = true;
    watch_server(&pass);

    let report = pass.harness.pass_after(&pass.items, false, || {
        pass.warm_also("demo");
        push(repos.peer.path());
        push(repos.home.path());
    });
    assert_eq!(report["merged_not_done"], 2, "{report}");
    assert_eq!(
        keys(&report, "would_close"),
        ["plangraph:HERE", "plangraph:THERE"],
        "{report}"
    );
    assert_eq!(
        report["moved_projects"],
        json!(["demo", "plangraph"]),
        "{report}"
    );
    assert_eq!(report["unread_projects"], json!([]), "{report}");
}

/// A project with no index at all is named as unread and the others are still counted.
#[test]
fn the_watch_report_names_the_project_it_could_not_read() {
    let Some(py) = interpreter_with(
        module_path!(),
        "the_watch_report_names_the_project_it_could_not_read",
        child,
    ) else {
        return;
    };
    let repos = Repos::new();
    let mut pass = repos.pass(&py, &["HERE"]);
    pass.harness.watched = true;
    watch_server(&pass);

    // The peer is never warmed: every item reads it and stays unjudged.
    let report = pass.harness.pass_after(&pass.items, false, || ());
    assert_eq!(report["merged_not_done"], 0, "{report}");
    assert_eq!(report["unread_projects"], json!(["demo"]), "{report}");
    assert_eq!(report["listed"], json!([]), "{report}");
    assert_eq!(report["merged_open_unread"], json!(["demo"]), "{report}");
    assert_eq!(report["alert"], false, "{report}");
}

/// Serve the watch report the way the daemon does, from a committed reader of the Store.
fn watch_server(pass: &Pass<'_>) {
    let py = pass.harness.py;
    // The alert table is a mock here: no earlier observation exists.
    let mocks = py.module("unittest.mock").unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let absent = mocks
        .attr("Mock")
        .unwrap()
        .call(&[], &[("return_value", &none)])
        .unwrap();
    pass.harness.store.set("_alert_row", &absent).unwrap();
    // Nothing waits for a deployment, so the report's verdict rests on the indexes alone.
    let nothing = py.json(&json!([])).unwrap();
    for (name, value) in [("_live_status", &none), ("_deploy_pending", &nothing)] {
        let stub = mocks
            .attr("Mock")
            .unwrap()
            .call(&[], &[("return_value", value)])
            .unwrap();
        pass.harness.store.set(name, &stub).unwrap();
    }
    pass.harness
        .server
        .set("read_path", &py.text("configured").unwrap())
        .unwrap();
    // Last, so the committed reader it hands out holds the stubs above.
    pass.session();
}
