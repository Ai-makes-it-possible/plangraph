//! Exercise the batch binding over the Keeper store in an isolated interpreter.
use super::{install, Interpreter};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
use pyo3::{prelude::*, types::PyDict};
use serde_json::Value;
use std::ffi::CString;

mod fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/keeper_batch_graph/fixture.rs"
    ));
}

/// Run fixture Python in the native binding's interpreter and return its result.
fn run(py: &Interpreter, script: &str, native: bool) -> Value {
    if native {
        install(py).unwrap();
    }
    Python::attach(|py| -> PyResult<Value> {
        let vars = PyDict::new(py);
        let source = CString::new(format!("{}\n{script}", fixture::FIXTURE)).unwrap();
        py.run(&source, Some(&vars), None)?;
        let result = vars.get_item("result")?.expect("fixture result");
        let json: String = py
            .import("json")?
            .call_method1("dumps", (result,))?
            .extract()?;
        Ok(serde_json::from_str(&json).unwrap())
    })
    .unwrap()
}

/// Start a subprocess so test hooks on the Store class cannot leak to another test.
fn interpreter(name: &str) -> Option<Interpreter> {
    interpreter_with(module_path!(), name, |child| {
        child.env_remove("PG_DSN").env_remove("PG_SCHEMA");
    })
}

#[test]
fn four_hundred_changes_read_the_item_table_at_most_twice() {
    let Some(py) = interpreter("four_hundred_changes_read_the_item_table_at_most_twice") else {
        return;
    };
    let record = run(&py, "result = benchmark()", true);
    println!("{record}");
    assert_eq!(record["ops"], 400);
    assert!(record["items"].as_u64().unwrap() <= 2, "{record}");
    assert!(record["edges"].as_u64().unwrap() <= 2, "{record}");
}

#[test]
fn the_number_of_statements_does_not_grow_with_the_graph() {
    let Some(py) = interpreter("the_number_of_statements_does_not_grow_with_the_graph") else {
        return;
    };
    let result = run(
        &py,
        r#"
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    result = [run(root / f"{n}.db", n, 2) for n in (12, 3400)]
"#,
        true,
    );
    assert_eq!(result[0]["sql"], result[1]["sql"], "{result}");
}

const CASES: &str = r#"
with tempfile.TemporaryDirectory() as tmp:
    raw = open_sqlite(Path(tmp) / "fixture.db")
    router = auth.authenticate(raw, auth.add_principal(raw, "router", "router", []))
    seed(raw, 12, 2)
    counted = Counted(raw)
    store = Store(counted, clock=lambda: 1700000000)
    cancel = {"op":"cancel", "key":"demo:K0004", "reason":"Fixture retired"}
    edit = {"op":"edit", "key":"demo:K0002", "fields":{"depends_on":["demo:K0004"]}}
    priority = {"op":"priority", "key":"demo:K0001", "priority":4}
    graph = lambda: {row["key"]: row for row in store._all_items()}
    result = {}
    TEST_BODY
"#;

/// Run a small transaction fixture and capture data from its existing verb boundaries.
fn case(py: &Interpreter, body: &str, native: bool) -> Value {
    let body = body.trim().replace('\n', "\n    ");
    run(py, &CASES.replace("TEST_BODY", &body), native)
}

#[test]
fn a_change_sees_the_change_before_it() {
    let Some(py) = interpreter("a_change_sees_the_change_before_it") else {
        return;
    };
    let result = case(
        &py,
        "result = store.apply_ops(router, [cancel, edit], dry_run=True)",
        true,
    );
    assert_eq!(
        result["results"][1]["warnings"][0], "dropped cancelled dependency demo:K0004",
        "{result}"
    );
}

#[test]
fn a_caller_that_alters_its_items_changes_nothing_else() {
    let Some(py) = interpreter("a_caller_that_alters_its_items_changes_nothing_else") else {
        return;
    };
    let result = case(
        &py,
        r#"
guard = store._guarded_op
def guarded(*args):
    row = graph()["demo:K0004"]
    row["state"] = "cancelled"
    row["depends_on"].append("demo:GOAL")
    row["evidence_kinds"].append("intruder")
    actual = graph()["demo:K0004"]
    assert (actual["state"], actual["depends_on"], actual["evidence_kinds"]) == ("open", [], ["any"])
    return guard(*args)
store._guarded_op = guarded
result = store.apply_ops(router, [priority], dry_run=True)
"#,
        true,
    );
    assert_eq!(result["applied"], 1);
}

#[test]
fn a_refused_change_leaves_no_trace_in_the_held_graph() {
    let Some(py) = interpreter("a_refused_change_leaves_no_trace_in_the_held_graph") else {
        return;
    };
    let result = case(
        &py,
        r#"
guard = store._guarded_op
def guarded(principal, index, op, batch_ref, now):
    if index == 0:
        guard(principal, index, op, batch_ref, now)
        assert graph()["demo:K0004"]["state"] == "cancelled"
        raise Refused("validation", "injected after the write")
    assert graph()["demo:K0004"]["state"] == "open"
    return guard(principal, index, op, batch_ref, now)
store._guarded_op = guarded
try:
    store.apply_ops(router, [cancel, priority])
except Refused as refusal:
    result = {"error": refusal.code, "state": graph()["demo:K0004"]["state"]}
"#,
        true,
    );
    assert_eq!(
        result,
        serde_json::json!({"error": "validation", "state": "open"})
    );
}

mod reload;

/// A commit before the write transaction refreshes only changed rows.
#[test]
fn a_commit_between_reading_and_lock_is_seen() {
    if let Some(py) = interpreter("a_commit_between_reading_and_lock_is_seen") {
        reload::exercise(&py, false);
    }
}

/// Exercise the same position change against the native PostgreSQL adapter.
#[test]
fn postgres_a_commit_between_reading_and_lock_is_seen() {
    let Some(dsn) = pg_worker_core::test_postgres::authorized_dsn() else {
        eprintln!("SKIP keeper batch fixture: no authorized Postgres test DSN");
        return;
    };
    let Some(py) = interpreter_with(
        module_path!(),
        "postgres_a_commit_between_reading_and_lock_is_seen",
        |child| {
            child.env("PG_DSN", dsn).env_remove("PG_SCHEMA");
        },
    ) else {
        return;
    };
    reload::exercise(&py, true);
}

#[test]
fn postgres_reads_committed_items_outside_the_http_lock() {
    let Some(dsn) = pg_worker_core::test_postgres::authorized_dsn() else {
        eprintln!("SKIP keeper batch fixture: no authorized Postgres test DSN");
        return;
    };
    let Some(py) = interpreter_with(
        module_path!(),
        "postgres_reads_committed_items_outside_the_http_lock",
        |child| {
            child.env("PG_DSN", dsn).env_remove("PG_SCHEMA");
        },
    ) else {
        return;
    };
    let result = run(
        &py,
        r#"
import contextlib
import threading
import types
from plangraph.keeper.api import KeeperHandler
with tempfile.TemporaryDirectory() as tmp:
    path = Path(tmp) / "keeper.db"
    raw = db.open_db(path, create=True)
    router = auth.authenticate(raw, auth.add_principal(raw, "router", "router", []))
    seed(raw, 12, 2)
    lock = threading.RLock()
    counts = Counter()
    @contextlib.contextmanager
    def read_store():
        assert not lock._is_owned()
        with db.read_transaction(path, schema=raw.schema) as reader:
            counted = Counted(reader)
            yield Store(counted)
            counts.update(counted.counts)
    handler = object.__new__(KeeperHandler)
    handler.headers = {}
    handler.server = types.SimpleNamespace(lock=lock, read_schema=raw.schema, read_store=read_store)
    store = Store(raw, clock=lambda: 1700000000)
    handler._write = lambda verb, body, principal, extra: store.apply_ops(principal, body["ops"])
    ops = [
        {"op":"cancel", "key":"demo:K0004", "reason":"Fixture retired"},
        {"op":"edit", "key":"demo:K0002", "fields":{"depends_on":["demo:K0004"]}},
    ]
    output = __import__("io").StringIO()
    with contextlib.redirect_stderr(output), timing.RequestTimer(lock, "write", verb="apply_ops"):
        reply, _ = handler._request_write("apply_ops", {"ops": ops}, router, "")
    raw.close()
    result = {"reply":reply, "items":counts["items"], "timing":output.getvalue()}
"#,
        true,
    );
    assert_eq!(result["items"], 1, "{result}");
    assert_eq!(
        result["reply"]["results"][1]["warnings"][0], "dropped cancelled dependency demo:K0004",
        "{result}"
    );
    assert!(
        result["timing"]
            .as_str()
            .unwrap()
            .contains("changes=2 whole_item_reads=1"),
        "{result}"
    );
}

#[test]
fn an_unreadable_position_reads_inside_the_lock() {
    let Some(py) = interpreter("an_unreadable_position_reads_inside_the_lock") else {
        return;
    };
    let result = case(
        &py,
        r#"
execute = counted.execute
def unavailable(sql, params=()):
    if sql == "PRAGMA data_version":
        raise sqlite3.OperationalError("position unavailable")
    if sql == "SELECT * FROM items ORDER BY key":
        assert raw.in_transaction
    return execute(sql, params)
counted.execute = unavailable
result = store.apply_ops(router, [priority], dry_run=True)
assert counted.counts["items"] == 1, counted.counts
"#,
        true,
    );
    assert_eq!(result["applied"], 1);
}

#[test]
fn the_graph_ends_with_every_way_out() {
    let Some(py) = interpreter("the_graph_ends_with_every_way_out") else {
        return;
    };
    case(
        &py,
        r#"
def check(ops, **options):
    try:
        store.apply_ops(router, ops, **options)
    finally:
        assert store.conn is counted
        assert store._batch is None
        assert not raw.in_transaction
check([priority])
check([priority], dry_run=True)
try:
    check([cancel, dict(cancel, key="demo:MISSING")])
except Refused:
    pass
for error in (TimeoutError("timeout"), __import__("plangraph.keeper.errors", fromlist=["ConnectionLost"]).ConnectionLost("commit")):
    guarded = store._guarded_op
    def fail(*args):
        guarded(*args)
        raise error
    store._guarded_op = fail
    try:
        check([cancel])
    except type(error):
        pass
    finally:
        store._guarded_op = guarded
assert graph()["demo:K0004"]["state"] == "open"
"#,
        true,
    );
}

#[test]
fn answers_equal_the_recorded_ones() {
    let Some(py) = interpreter("answers_equal_the_recorded_ones") else {
        return;
    };
    let cases = r#"
def reply(who, ops, **options):
    try:
        return store.apply_ops(who, ops, **options)
    except Refused as exc:
        return exc.code, exc.msg
result = [
    reply(router, [priority, edit], dry_run=True),
    reply(router, [cancel, dict(cancel, key="demo:MISSING"), dict(cancel, key="demo:MISSING2")]),
    reply(router, [cancel, edit, priority]),
]
lead = auth.authenticate(raw, auth.add_principal(raw, "lead", "l1", ["demo"]))
store.grant_apply(router, "lead", "demo")
result.append(reply(lead, [priority, dict(priority, key="demo:K0002")]))
os.environ["PG_OVERSIGHT_LIVE"] = "1"
auth.add_oversight_principal(raw, "oversight", ["demo"])
store.add_decision(router, "D-900", "operator", "Fixture grant", waives=["oversight-live"])
from unittest.mock import patch
with patch("plangraph.keeper.store_oversight.secrets.token_urlsafe", return_value="fixture-token"):
    token = store.mint_oversight_token("oversight", go_decision="D-900", reason="Fixture grant")
oversight = auth.authenticate(raw, token["token"], now=store.now())
over = dict(priority, key="demo:K0002", priority=5, reason="Fixture priority", finding="fixture-1")
result.append(reply(oversight, [over], batch_ref="fixture", dry_run=True))
result.append(reply(oversight, [over], batch_ref="fixture"))
result.append(reply(oversight, [dict(cancel, reason="Fixture refusal", finding="fixture-2")],
                    batch_ref="fixture"))
result.append([list(row) for row in raw.execute("SELECT * FROM events ORDER BY seq")])
result.append([list(row) for row in raw.execute("SELECT * FROM oversight_ops ORDER BY id")])
result = json.dumps(result, ensure_ascii=False, separators=(",", ":"))
"#;
    let before = case(&py, cases, false);
    let after = case(&py, cases, true);
    assert_eq!(after, before);
}

/// Profile a separate native run so instrumentation cannot skew the timed samples.
fn profile_benchmark() {
    let Some(path) = std::env::var_os("BATCH_FIXTURE_PROFILE") else {
        return;
    };
    Python::attach(|py| -> PyResult<()> {
        let vars = PyDict::new(py);
        py.run(&CString::new(fixture::FIXTURE).unwrap(), Some(&vars), None)?;
        let benchmark = vars.get_item("benchmark")?.expect("fixture benchmark");
        let profiler = py.import("cProfile")?.getattr("Profile")?.call0()?;
        profiler.call_method1("runcall", (benchmark,))?;
        profiler.call_method1("dump_stats", (std::path::PathBuf::from(path),))?;
        Ok(())
    })
    .unwrap();
}

/// Allow room for fixture variance while guarding the measured lock hold.
#[test]
#[ignore = "optimized lock-budget measurement; target 1 s, open"]
fn the_lock_hold_stays_within_the_regression_budget() {
    const REGRESSION_LIMIT_MS: u64 = 6_000;
    let Some(py) = interpreter("the_lock_hold_stays_within_the_regression_budget") else {
        return;
    };
    let result = run(&py, "result = [benchmark() for _ in range(3)]", true);
    println!("{result}");
    profile_benchmark();
    assert!(
        result
            .as_array()
            .unwrap()
            .iter()
            .any(|run| run["hold_ms"].as_u64().unwrap() < REGRESSION_LIMIT_MS),
        "target 1 s, open; regression limit {REGRESSION_LIMIT_MS} ms: {result}"
    );
}
