use super::*;
use crate::keeper_policy::refresh_preview::writer_tests;

#[path = "daemon_wiring_tests.rs"]
mod wiring;

/// Exercise a first scheduled apply through the authenticated native control.
#[test]
fn scheduled_bootstrap_uses_recorded_merge_and_closes_older_pending_work() {
    let Some(py) = test_interpreter(
        module_path!(),
        "scheduled_bootstrap_uses_recorded_merge_and_closes_older_pending_work",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, false);
    let report = fixture.pass();
    assert_eq!(report["scan"], "ready", "{report}");
    assert_eq!(
        report["closed"],
        json!(["demo:NEW", "demo:WAIT"]),
        "{report}"
    );
    assert_eq!(report["seeded_from"]["demo"], fixture.seed);
    assert_eq!(fixture.ledger().repositories()["demo"].tip, fixture.tip);
    assert!(fixture.ledger().repositories()["demo"]
        .unresolved
        .is_empty());
}

/// A bad pin does not block other repos, and an unwarmed repo is retried after partial settlement.
#[test]
fn scheduled_bootstrap_retries_unseeded_repositories() {
    let Some(py) = test_interpreter(
        module_path!(),
        "scheduled_bootstrap_retries_unseeded_repositories",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, true);
    fixture.warm(&json!({
        "demo":{"target":fixture.tip, "commits":{}},
        "peer":{"target":fixture.tip, "commits":{}},
    }));
    let report = fixture.pass();
    assert_eq!(report["scan"], "ready", "{report}");
    assert!(fixture.ledger().repositories().contains_key("demo"));
    assert!(!fixture.ledger().repositories().contains_key("peer"));

    commit(fixture.peer.path(), "repaired peer tip");
    let peer_tip = git(fixture.peer.path(), &["rev-parse", "HEAD"]);
    fixture.assert_peer_retry(&peer_tip);
}

/// A pinned project with no warmed index stays unseeded until a successful later cycle.
#[test]
fn scheduled_bootstrap_retries_a_repository_that_did_not_warm() {
    let Some(py) = test_interpreter(
        module_path!(),
        "scheduled_bootstrap_retries_a_repository_that_did_not_warm",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, true);
    commit(fixture.peer.path(), "peer tip");
    let peer_tip = git(fixture.peer.path(), &["rev-parse", "HEAD"]);
    let report = fixture.pass();
    assert_eq!(report["scan"], "ready", "{report}");
    assert!(!fixture.ledger().repositories().contains_key("peer"));
    fixture.assert_peer_retry(&peer_tip);
}

/// The watched report evaluates its pinned index outside the writer lock.
#[test]
fn watched_reconcile_reuses_published_index_without_holding_writer_lock() {
    let Some(py) = test_interpreter(
        module_path!(),
        "watched_reconcile_reuses_published_index_without_holding_writer_lock",
    ) else {
        return;
    };
    crate::keeper_policy::refresh_preview::python::reconcile_tests::exercise_watched_report(&py)
        .unwrap();
}

/// Quiet timing paths do not print tracebacks or modify a previous timing line.
#[test]
fn keeper_rss_ignores_unsampled_and_suppressed_timing_lines() {
    let Some(py) = test_interpreter(
        module_path!(),
        "keeper_rss_ignores_unsampled_and_suppressed_timing_lines",
    ) else {
        return;
    };
    crate::keeper_policy::refresh_preview::python::request_rss::exercise_emissions(&py).unwrap();
}

/// Exercise the native scoped apply route with an unlocked proof and a stale row rollback.
#[test]
fn scoped_apply_prepares_evidence_unlocked_and_restores_the_reader() {
    let Some(py) = test_interpreter(
        module_path!(),
        "scoped_apply_prepares_evidence_unlocked_and_restores_the_reader",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, false);
    crate::keeper_policy::refresh_preview::python::frozen_apply_tests::configure(
        &py,
        &fixture.namespace,
        &fixture.tip,
    )
    .unwrap();
    let report = fixture.pass();
    assert_eq!(report["scan"], "ready", "{report}");
    assert_eq!(report["closed"], json!(["demo:NEW"]), "{report}");
}

/// Persisted daemon reports carry the failed apply reason across the Python boundary.
#[test]
fn scoped_apply_keeps_python_error_in_the_report() {
    let Some(py) = test_interpreter(
        module_path!(),
        "scoped_apply_keeps_python_error_in_the_report",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, false);
    use crate::keeper_policy::refresh_preview::python::frozen_apply_tests::{
        configure, exercise_error_reports,
    };
    configure(&py, &fixture.namespace, &fixture.tip).unwrap();
    exercise_error_reports(&py, &fixture.namespace, || fixture.pass()).unwrap();
}

/// Reject a broken exact selector even though libtest returns success with zero tests.
#[test]
fn bootstrap_reexec_rejects_zero_selected_tests() {
    let result =
        std::panic::catch_unwind(|| test_interpreter(module_path!(), "missing_bootstrap_test"));
    let Err(error) = result else {
        panic!("libtest did not execute the requested bootstrap test");
    };
    let message = error.downcast_ref::<String>().unwrap();
    assert!(message.contains("test result: ok. 0 passed;"), "{message}");
}

/// Isolate the embedded interpreter from other libtest threads.
fn test_interpreter(module: &str, name: &str) -> Option<Python> {
    super::test_support::interpreter_with(module, name, |child| {
        let home = tempfile::tempdir().unwrap();
        child.env("HOME", home.path());
        home
    })
}

struct Fixture<'py> {
    py: &'py Python,
    _root: tempfile::TempDir,
    peer: tempfile::TempDir,
    namespace: Object<'py>,
    cursor: PathBuf,
    seed: String,
    tip: String,
    warm: Object<'py>,
}

impl<'py> Fixture<'py> {
    /// Build real Git history and replace only the store, forge and index-builder boundaries.
    fn new(py: &'py Python, include_peer: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let peer = tempfile::tempdir().unwrap();
        for path in [root.path(), peer.path()] {
            git(path, &["init", "-qb", "main"]);
        }
        commit(root.path(), "older pending\n\nPlan-Item: demo:WAIT");
        commit(root.path(), "recorded merge");
        let seed = git(root.path(), &["rev-parse", "HEAD"]);
        commit(root.path(), "new delivery\n\nPlan-Item: demo:NEW");
        let tip = git(root.path(), &["rev-parse", "HEAD"]);
        let cursor = root.path().join("cursor.json");
        let namespace = py.dict().unwrap();
        for (name, value) in [
            ("root", py.text(root.path().to_str().unwrap()).unwrap()),
            ("base", py.text(&seed).unwrap()),
            (
                "install_native",
                py.daemon_ready(
                    &py.json(&json!({
                        "config":root.path().join("keeper.json"), "cursor_state":cursor
                    }))
                    .unwrap(),
                )
                .unwrap(),
            ),
        ] {
            namespace
                .method("__setitem__", &[&py.text(name).unwrap(), &value])
                .unwrap();
        }
        let setup = writer_tests::BOOTSTRAP
            .split_once("assert pages == []")
            .unwrap()
            .0;
        py.module("builtins")
            .unwrap()
            .method("exec", &[&py.text(setup).unwrap(), &namespace])
            .unwrap();
        let get = |key| {
            namespace
                .method("__getitem__", &[&py.text(key).unwrap()])
                .unwrap()
        };
        namespace
            .method(
                "__setitem__",
                &[&py.text("tip").unwrap(), &py.text(&tip).unwrap()],
            )
            .unwrap();
        get("closed")
            .method("add", &[&py.text("demo:UNRELATED").unwrap()])
            .unwrap();
        let projects = if include_peer {
            json!({"demo":root.path(),"peer":peer.path()})
        } else {
            json!({"demo":root.path()})
        };
        let adapter = py
            .module("plangraph.keeper.evidence_git")
            .unwrap()
            .method("GitAdapter", &[&py.json(&projects).unwrap()])
            .unwrap();
        namespace
            .method("__setitem__", &[&py.text("adapter").unwrap(), &adapter])
            .unwrap();

        let row = py
            .json(&json!({"proofs":json!([{"prs":[{"merge_sha":seed}]}]).to_string()}))
            .unwrap();
        let db = constant_mock(py, &row);
        let query = constant_mock(py, &row);
        query.set("fetchone", &constant_mock(py, &row)).unwrap();
        db.set("execute", &constant_mock(py, &query)).unwrap();
        get("reader").set("conn", &db).unwrap();
        let warm = py.dict().unwrap();
        let fixture = Self {
            py,
            _root: root,
            peer,
            namespace,
            cursor,
            seed,
            tip,
            warm,
        };
        fixture.warm(&json!({"demo":{"target":fixture.tip, "commits":{}}}));
        fixture
    }

    /// Return an empty close page after the first pass has processed both items.
    fn no_pending_pages(&self) {
        let py = self.py;
        let store = self
            .namespace
            .method("__getitem__", &[&py.text("store").unwrap()])
            .unwrap();
        let page = py
            .json(&json!({
                "closed":[], "listed":[], "deployment_pending":[], "parts":[], "would_close":[]
            }))
            .unwrap();
        store
            .set("close_merged_auto", &constant_mock(py, &page))
            .unwrap();
    }

    /// Seed the recovered peer while keeping the already evaluated repository settled.
    fn assert_peer_retry(&self, peer_tip: &str) {
        let before = self.ledger();
        self.warm(&json!({"demo":{"target":self.tip}, "peer":{"target":peer_tip}}));
        self.no_pending_pages();
        let report = self.pass();
        assert_eq!(report["scan"], "ready", "{report}");
        assert_eq!(report["seeded_from"], json!({"peer": peer_tip}), "{report}");
        let after = self.ledger();
        assert_eq!(after.repositories()["peer"].tip, peer_tip);
        assert_eq!(after.repositories()["demo"], before.repositories()["demo"]);
    }

    /// Change which repository tips the scan completed for this generation.
    fn warm(&self, indexes: &Value) {
        self.warm.method("clear", &[]).unwrap();
        self.warm
            .method(
                "update",
                &[&self.py.json(&json!({"_warmed":indexes})).unwrap()],
            )
            .unwrap();
    }

    /// Dispatch the same applying request used by merge-close --keeper-scope.
    fn pass(&self) -> Value {
        let py = self.py;
        let get = |key| {
            self.namespace
                .method("__getitem__", &[&py.text(key).unwrap()])
                .unwrap()
        };
        let ns = py
            .module("types")
            .unwrap()
            .attr("SimpleNamespace")
            .unwrap()
            .call(&[], &[])
            .unwrap();
        ns.set("state", &py.text("ready").unwrap()).unwrap();
        ns.set("_bundle", &self.warm).unwrap();
        ns.set(
            "_build",
            &constant_mock(py, &py.json(&Value::Null).unwrap()),
        )
        .unwrap();
        ns.set("_read_candidates", &get("read_candidates")).unwrap();
        let patch = get("patch").attr("object").unwrap();
        let replace = patch
            .call(
                &[
                    &get("api_routes"),
                    &py.text("MergeRefresh").unwrap(),
                    &constant_mock(py, &ns),
                ],
                &[],
            )
            .unwrap();
        let snapshot = get("patch")
            .call(
                &[&py.text("plangraph.fleet_snapshot.load_fleet").unwrap()],
                &[("return_value", &py.json(&Value::Null).unwrap())],
            )
            .unwrap();
        let request = || {
            get("request")
                .call(&[&py.json(&json!({"apply":true})).unwrap()], &[])?
                .decode_json()
        };
        py.with(&replace, |_| py.with(&snapshot, |_| request()))
            .unwrap()
    }

    /// Read the durable cursor published by the applying request.
    fn ledger(&self) -> Ledger {
        Ledger::read(&self.cursor).unwrap()
    }
}

/// Build a Python fixture callable with a fixed return value.
fn constant_mock<'py>(py: &'py Python, value: &Object<'py>) -> Object<'py> {
    py.module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[("return_value", value)])
        .unwrap()
}

/// Run fixture Git without inheriting the host repository.
fn git(path: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(path)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Add a fixture landing to the default history.
fn commit(path: &Path, subject: &str) {
    git(path, &["commit", "--allow-empty", "-qm", subject]);
}

include!("daemon_tests/messages_wait.rs");
include!("daemon_tests/feeder_backoff.rs");

/// A Keeper child that gets SIGTERM names its sender and then stops by its own handler. The
/// database and the HTTP server are stand-ins; the daemon's loop and handlers are the real ones.
#[test]
fn a_keeper_child_names_the_sender_of_its_sigterm_and_stops() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Command, Stdio};

    let name = "a_keeper_child_names_the_sender_of_its_sigterm_and_stops";
    let child_setting = "PG_KEEPER_BOOTSTRAP_TEST_CHILD";
    if std::env::var_os(child_setting).is_some() {
        crate::keeper_policy::signal_sender::record_senders();
        let py = super::test_support::interpreter_for(module_path!(), name).unwrap();
        assert_eq!(run_stand_in_keeper(&py), 0);
        return;
    }
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{module}::{name}"), "--nocapture"])
        .env(child_setting, "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("keeper-ready") {
        line.clear();
        if output.read_line(&mut line).unwrap() == 0 {
            let mut errors = String::new();
            child
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut errors)
                .unwrap();
            panic!("the Keeper ended before it was ready: {errors}");
        }
    }
    let mut shell = Command::new("sh")
        .args(["-c", &format!("kill -TERM {}; sleep 2", child.id())])
        .spawn()
        .unwrap();
    let status = child.wait().unwrap();
    let mut errors = String::new();
    child.stderr.unwrap().read_to_string(&mut errors).unwrap();
    assert!(status.success(), "{status:?} {errors}");
    // SAFETY: getuid takes no arguments.
    let uid = unsafe { libc::getuid() };
    let sender = format!("keeper: SIGTERM from pid {} uid {uid}: sh", shell.id());
    assert!(errors.lines().any(|line| line == sender), "{errors}");
    shell.wait().unwrap();
}

/// Run the real daemon over stand-ins for everything it would open.
fn run_stand_in_keeper(py: &Python) -> i32 {
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
    let mocks = py.module("unittest.mock").unwrap();
    let stand_in = || mocks.attr("MagicMock").unwrap().call(&[], &[]).unwrap();
    let daemon = py.module("plangraph.keeper.daemon").unwrap();
    for part in [
        "kdb",
        "_make_store",
        "write_loaded_state",
        "outage",
        "timing",
    ] {
        daemon.set(part, &stand_in()).unwrap();
    }
    let anchor = stand_in();
    let disabled = anchor.attr("enabled").unwrap();
    disabled
        .set("return_value", &builtins.attr("False").unwrap())
        .unwrap();
    daemon.set("anchor", &anchor).unwrap();
    let api = stand_in();
    let server = api.attr("make_server").unwrap();
    let server = server.attr("return_value").unwrap();
    for field in ["fatal_reason", "anchorer", "read_path"] {
        server.set(field, &none).unwrap();
    }
    daemon.set("api", &api).unwrap();
    let config = stand_in();
    config.set("backup_prune", &none).unwrap();
    let print = builtins.attr("print").unwrap();
    let ready = py
        .module("functools")
        .unwrap()
        .attr("partial")
        .unwrap()
        .call(
            &[&print, &py.text("keeper-ready").unwrap()],
            &[("flush", &builtins.attr("True").unwrap())],
        )
        .unwrap();
    py.call_daemon(&config, &ready).unwrap()
}
