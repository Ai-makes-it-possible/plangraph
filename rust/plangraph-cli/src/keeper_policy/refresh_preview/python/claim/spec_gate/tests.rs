//! Drive the gate through the production bindings over the Store's claim verbs and real Git. With
//! a test database the claims run on the real Store, else on its real verbs over two tables.
use super::super::super::super::daemon::test_support::interpreter_with;
use super::super::super::{Object, Python};
use super::super::tests::{git, keeper_postgres};
use pyo3::{
    prelude::*,
    types::{PyDict, PyList},
};
use serde_json::{json, Value};
use std::fs;

mod budget;
mod daemon;

/// A repository whose main holds the packet of `READY` alone, and the namespace of a fixture.
fn repository(py: &Python) -> (tempfile::TempDir, Object<'_>) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join("docs/specs")).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    for (file, text) in [
        ("md", "# READY\n"),
        ("card.yaml", "{}\n"),
        ("tree.tsv", "\n"),
    ] {
        fs::write(repo.join(format!("docs/specs/READY.{file}")), text).unwrap();
    }
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "packet"]);
    let namespace = py.json(&json!({"repo":repo, "state":dir.path()})).unwrap();
    (dir, namespace)
}

/// Execute one of the fixture scripts in the namespace.
fn run(py: &Python, namespace: &Object<'_>, script: &str) {
    py.module("builtins")
        .unwrap()
        .method("exec", &[&py.text(script).unwrap(), namespace])
        .unwrap();
}

/// A name of the fixture namespace.
fn get<'py>(py: &'py Python, namespace: &Object<'py>, name: &str) -> Object<'py> {
    namespace
        .method("__getitem__", &[&py.text(name).unwrap()])
        .unwrap()
}

/// Run `drive` on the fixture namespace, with the interpreter's own objects.
fn with_fixture(
    py: &Python,
    namespace: &Object<'_>,
    drive: impl FnOnce(&Bound<'_, PyAny>) -> PyResult<()>,
) {
    py.module("sys").unwrap().set("fixture", namespace).unwrap();
    pyo3::Python::attach(|py| drive(&py.import("sys")?.getattr("fixture")?)).unwrap();
}

/// The lead's claim of `demo:KEY`: its epoch, else the refusal.
fn claim(fixture: &Bound<'_, PyAny>, key: &str) -> PyResult<Result<u64, String>> {
    let lead = fixture.get_item("lead")?;
    let store = fixture.get_item("store")?;
    Ok(
        match store.call_method1("claim", (lead, format!("demo:{key}"))) {
            Ok(reply) => Ok(reply.get_item("epoch")?.extract()?),
            Err(refused) => Err(refused.value(fixture.py()).to_string()),
        },
    )
}

/// The registered route as the lead calls it.
fn route<'py>(fixture: &Bound<'py, PyAny>, body: Value) -> PyResult<Value> {
    let py = fixture.py();
    let body = py
        .import("json")?
        .call_method1("loads", (body.to_string(),))?;
    let reply = py
        .import("plangraph.keeper.api_routes")?
        .getattr("ROUTER_VERBS")?
        .get_item("spec_gate")?
        .call1((
            fixture.get_item("store")?,
            fixture.get_item("lead")?,
            body,
            py.None(),
        ))?;
    value(&reply)
}

/// A reply of the Store or the route as JSON.
fn value(reply: &Bound<'_, PyAny>) -> PyResult<Value> {
    let json = reply.py().import("json")?;
    let text: String = json.call_method1("dumps", (reply,))?.extract()?;
    Ok(serde_json::from_str(&text).unwrap())
}

/// Every record of the gate as `key word message`.
fn records(fixture: &Bound<'_, PyAny>) -> PyResult<Vec<String>> {
    let sql = "SELECT key || ' ' || code || ' ' || msg FROM audit_log \
               WHERE action='spec_gate' ORDER BY id";
    let rows = fixture
        .get_item("store")?
        .getattr("conn")?
        .call_method1("execute", (sql,))?
        .call_method0("fetchall")?;
    rows.try_iter()?
        .map(|row| row?.get_item(0)?.extract())
        .collect()
}

/// The in-memory fixture's `_write` keeps the transaction of a refused claim open.
fn roll_back(fixture: &Bound<'_, PyAny>) -> PyResult<()> {
    let conn = fixture.get_item("store")?.getattr("conn")?;
    if conn
        .getattr("in_transaction")
        .is_ok_and(|open| open.is_truthy().unwrap_or(false))
    {
        conn.call_method0("rollback")?;
    }
    Ok(())
}

/// Claim and batch claim in both modes, the claim for spec work, an unreadable main and the report.
fn claims_in_both_modes(fixture: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = fixture.py();
    let lanes = vec!["BARE", "READY", "NOPE", "BATCH", "BLIND", "HAND"];
    fixture.get_item("define")?.call1((lanes,))?;
    // Defining and planning an item without a spec stays allowed.
    assert!(records(fixture)?.is_empty());

    // Notice is the default: the claim goes on and is counted once, a whole packet is not.
    assert_eq!(claim(fixture, "BARE")?, Ok(1));
    assert_eq!(claim(fixture, "READY")?, Ok(1));
    let noticed = "demo:BARE needs_spec mode=notice docs/specs/BARE.md is not on main";
    assert_eq!(records(fixture)?, [noticed]);

    let settings = fixture.get_item("settings")?;
    let demo = settings.get_item("repos")?.get_item("demo")?;
    demo.set_item("spec_gate", "refuse")?;
    let refusal = "needs_spec: demo:NOPE: docs/specs/NOPE.md is not on main";
    assert_eq!(claim(fixture, "NOPE")?, Err(refusal.to_owned()));
    assert_eq!(
        records(fixture)?.last().unwrap(),
        "demo:NOPE needs_spec mode=refuse docs/specs/NOPE.md is not on main"
    );
    // A live claim and an item that is not a lane are never asked.
    for key in ["BARE", "ASK"] {
        let said = claim(fixture, key)?.err().unwrap_or_default();
        assert!(!said.starts_with("needs_spec"), "{key}: {said}");
        roll_back(fixture)?;
    }
    assert_eq!(records(fixture)?.len(), 2);

    // A refused member of a batch claim gets its own error row.
    let batch = fixture.get_item("store")?.call_method1(
        "claim_batch",
        (fixture.get_item("lead")?, vec!["demo:BATCH", "demo:BARE"]),
    )?;
    let batch = value(&batch)?;
    let row = batch["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == "demo:BATCH")
        .unwrap();
    assert_eq!(row["error"], "needs_spec", "{batch}");

    // A claim to write or refresh the spec is never refused; the next claim is judged again.
    let claimed = route(fixture, json!({"claim_for_spec":"demo:NOPE"}))?;
    assert_eq!(claimed["epoch"], 1, "{claimed}");
    assert!(claim(fixture, "BATCH")?.is_err());

    // An unreadable main is its own word: refused only in refuse mode.
    demo.set_item("ref", "no-such-main")?;
    let adapter = py
        .import("plangraph.keeper.evidence_git")?
        .getattr("GitAdapter")?
        .call1((settings.get_item("repos")?,))?;
    let context = PyDict::new(py);
    context.set_item("git", adapter)?;
    fixture.get_item("store")?.setattr("ctx", context)?;
    let blind = claim(fixture, "BLIND")?.unwrap_err();
    assert!(
        blind.starts_with("unknown: demo:BLIND: ") && blind.contains("unreadable"),
        "{blind}"
    );
    demo.del_item("spec_gate")?;
    assert_eq!(claim(fixture, "BLIND")?, Ok(1));

    let report = route(fixture, json!({"report_hours":24}))?;
    assert_eq!(
        report,
        json!({"demo":{
            "needs_spec":{"starts":4, "keys":["demo:BARE", "demo:NOPE", "demo:BATCH"]},
            "unknown":{"starts":2, "keys":["demo:BLIND"]}}})
    );
    fixture.get_item("advance")?.call1((25 * 3600,))?;
    assert_eq!(route(fixture, json!({"report_hours":24}))?, json!({}));
    Ok(())
}

/// A connection lost under the judging or under the record keeps its type, which the Keeper's
/// handler answers with 503. `HAND` is open and main is unreadable.
fn lost_connection(fixture: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = fixture.py();
    let demo = fixture
        .get_item("settings")?
        .get_item("repos")?
        .get_item("demo")?;
    demo.set_item("spec_gate", "refuse")?;
    let store = fixture.get_item("store")?;
    let lost = py
        .import("plangraph.keeper.errors")?
        .call_method0("ConnectionLost")?;
    let mock = py.import("unittest.mock")?.getattr("Mock")?;
    // The claim reads the item first; the gate's own read is the second.
    let row = store.call_method1("_item", ("demo:HAND",))?;
    let reads = PyList::new(py, [row, lost.clone()])?.into_any();
    for (name, effect) in [("_item", reads), ("_audit", lost)] {
        let kwargs = PyDict::new(py);
        kwargs.set_item("side_effect", effect)?;
        store.setattr(name, mock.call((), Some(&kwargs))?)?;
        let error = store
            .call_method1("claim", (fixture.get_item("lead")?, "demo:HAND"))
            .unwrap_err();
        assert_eq!(error.get_type(py).name()?, "ConnectionLost", "{name}");
        store.delattr(name)?;
    }
    Ok(())
}

#[test]
fn claims_ask_for_the_packet_and_leave_one_record() {
    const DB: &str = "PG_NATIVE_SPEC_GATE_DB";
    let Some(py) = interpreter_with(
        module_path!(),
        "claims_ask_for_the_packet_and_leave_one_record",
        |child| {
            child.env_remove(DB);
            let postgres = keeper_postgres::command();
            if let Some(postgres) = &postgres {
                child.env(DB, "1");
                for (key, value) in postgres.get_envs() {
                    match value {
                        Some(value) => child.env(key, value),
                        None => child.env_remove(key),
                    };
                }
            }
            postgres
        },
    ) else {
        return;
    };
    let (_dir, namespace) = repository(&py);
    run(
        &py,
        &namespace,
        if std::env::var_os(DB).is_some() {
            STORE
        } else {
            VERBS
        },
    );
    let class = get(&py, &namespace, "store").attr("__class__").unwrap();
    py.bind_spec_gate(&class, &get(&py, &namespace, "settings"))
        .unwrap();
    with_fixture(&py, &namespace, |fixture| {
        claims_in_both_modes(fixture)?;
        lost_connection(fixture)
    });
}

/// The real Store on the test database.
const STORE: &str = r#"
from pathlib import Path

from keeper_util import World, defn
from plangraph.keeper.evidence_git import GitAdapter

world = World(Path(state))
store, router, lead = world.store, world.p("router"), world.p("l1main")
settings = {"repos": {"demo": {"path": repo, "ref": "main"}}}
store.ctx = {"git": GitAdapter(settings["repos"])}
advance = world.clock.advance

def define(lanes):
    store.create_items(router, [defn(name) for name in lanes]
        + [defn("ASK", kind="operator_task", operator=True)]
        + [defn("GOAL", lanes + ["ASK"], kind="goal")])
"#;

/// The real claim verbs; only what they read and write is kept, in memory.
const VERBS: &str = r#"
import contextlib, sqlite3
from types import SimpleNamespace

from plangraph.keeper.evidence_git import GitAdapter
from plangraph.keeper.store import Store as Real
from plangraph.keeper.store_verbs import VerbsMixin

class Store(VerbsMixin):
    _require_role = staticmethod(Real._require_role)
    _require_project = staticmethod(Real._require_project)
    _audit = Real._audit
    _iso = staticmethod(Real._iso)

    def __init__(self):
        self.ctx, self.time = {}, 1000.0
        self.conn = sqlite3.connect(":memory:", isolation_level=None)
        self.conn.row_factory = sqlite3.Row
        self.conn.execute("CREATE TABLE items(key TEXT PRIMARY KEY, project, kind, state,"
            " epoch, round, claimed_by, delegate, reviewer, lease_until, review_waiver, updated_at)")
        self.conn.execute("CREATE TABLE audit_log(id INTEGER PRIMARY KEY, ts, actor, role,"
            " action, key, ok, code, msg)")

    def now(self):
        return self.time

    def _adapter(self, name):
        return self.ctx.get(name)

    def _item(self, key):
        row = self.conn.execute("SELECT * FROM items WHERE key=?", (key,)).fetchone()
        return None if row is None else dict(row)

    _get_or_refuse = _item

    def resolve_key(self, key):
        return key

    def _run(self, principal, action, key, fn, **_):
        return fn(self.now())

    @contextlib.contextmanager
    def _write(self):
        self.conn.execute("BEGIN")
        yield
        self.conn.execute("COMMIT")

    def _lease_seconds(self, lease):
        return 60

    def _force_stale_reason(self, reason):
        return reason

    def _finish_retryable_write(self, principal, reply):
        return reply

    def _none(self, *args, **kwargs):
        return None

    _claim_train_for = _claim_guard = _check_principal = _assert_unlocked = _none
    _append = _record_claim_train = _alerts_count_refusal = _none

store = Store()
lead = SimpleNamespace(name="l1main", role="l1", projects=["demo"])
settings = {"repos": {"demo": {"path": repo, "ref": "main"}}}
store.ctx = {"git": GitAdapter(settings["repos"])}

def advance(seconds):
    store.time += seconds

def define(lanes):
    for name in lanes + ["ASK"]:
        store.conn.execute("INSERT INTO items(key,project,kind,state,epoch) VALUES(?,?,?,?,0)",
            ("demo:" + name, "demo", "operator_task" if name == "ASK" else "lane", "open"))
"#;
