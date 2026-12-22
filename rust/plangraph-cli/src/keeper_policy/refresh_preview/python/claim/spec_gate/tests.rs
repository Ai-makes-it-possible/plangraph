//! Drive the gate through the production bindings over the Store's claim verbs and real Git. With
//! a test database the scenario runs on the real Store, else on its real verbs over two tables.
use super::super::super::super::daemon::test_support::{interpreter_for, interpreter_with};
use super::super::super::{Object, Python};
use super::super::tests::{git, keeper_postgres};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::PermissionsExt as _};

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

/// The registered route as the daemon calls it; `Err` names the exception it left pending.
fn ask(py: &Python, namespace: &Object<'_>, body: Value) -> Result<Value, String> {
    let route = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("ROUTER_VERBS")
        .unwrap()
        .method("__getitem__", &[&py.text("spec_gate").unwrap()])
        .unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let args = [
        &get(py, namespace, "store"),
        &get(py, namespace, "lead"),
        &py.json(&body).unwrap(),
        &none,
    ];
    match route.call_preserving_error(&args, || Ok(())).unwrap() {
        Some(reply) => Ok(reply.decode_json().unwrap()),
        None => Err(py.exception_summary().unwrap()),
    }
}

#[test]
fn claims_and_starts_ask_for_the_packet_and_leave_one_record() {
    const DB: &str = "PG_NATIVE_SPEC_GATE_DB";
    let Some(py) = interpreter_with(
        module_path!(),
        "claims_and_starts_ask_for_the_packet_and_leave_one_record",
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
    run(&py, &namespace, SCENARIO);
    lost_connection_and_deadline(&py, &namespace);
}

/// What the scenario leaves behind: `HAND` is open and main is unreadable.
fn lost_connection_and_deadline(py: &Python, namespace: &Object<'_>) {
    let store = get(py, namespace, "store");
    let hand = json!({"keys":["demo:HAND"], "path":"hand"});
    // A connection lost under the record keeps its type, so the Keeper's handler takes it.
    let lost = py
        .module("plangraph.keeper.errors")
        .unwrap()
        .method("ConnectionLost", &[])
        .unwrap();
    let audit = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[("side_effect", &lost)])
        .unwrap();
    store.set("_audit", &audit).unwrap();
    assert_eq!(
        ask(py, namespace, hand.clone()),
        Err("ConnectionLost: statement".to_owned())
    );
    store.delete("_audit").unwrap();

    // A request that arrived 9 seconds ago is past the deadline: unknown, and no record.
    let recorded = ask(py, namespace, json!({"report_hours":48})).unwrap();
    let timing = py.module("plangraph.keeper.timing").unwrap();
    let now: f64 = timing.method("clock", &[]).unwrap().decode_json().unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let timer = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(
            &[],
            &[("start", &py.json(&(now - 9.0)).unwrap()), ("lock", &none)],
        )
        .unwrap();
    timing
        .attr("_request_timer")
        .unwrap()
        .method("set", &[&timer])
        .unwrap();
    assert_eq!(
        ask(py, namespace, hand).unwrap(),
        json!({"refused":null,
            "notices":["unknown: demo:HAND: the Keeper's deadline passed"]})
    );
    assert_eq!(
        ask(py, namespace, json!({"report_hours":48})).unwrap(),
        recorded
    );
}

/// Only the serving loop is replaced: what is installed when it starts is what the first
/// request meets, with the mode of the config file.
#[test]
fn the_daemon_installs_the_gate_before_it_serves() {
    let Some(py) = interpreter_for(
        module_path!(),
        "the_daemon_installs_the_gate_before_it_serves",
    ) else {
        return;
    };
    let (dir, namespace) = repository(&py);
    let file = dir.path().join("keeper.json");
    let config = json!({"repos":{"demo":{
        "path":dir.path().join("repo"), "ref":"main", "spec_gate":"refuse"}}});
    fs::write(&file, config.to_string()).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let config = py
        .module("plangraph.keeper.config")
        .unwrap()
        .method("load_config", &[&py.text(file.to_str().unwrap()).unwrap()])
        .unwrap();
    let serve = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[("return_value", &py.int(0).unwrap())])
        .unwrap();
    py.module("plangraph.keeper.daemon")
        .unwrap()
        .set("run", &serve)
        .unwrap();
    assert_eq!(py.run_daemon(&config, &py.dict().unwrap()), Ok(0));

    let builtins = py.module("builtins").unwrap();
    let wrapped = py
        .module("functools")
        .unwrap()
        .attr("partialmethod")
        .unwrap();
    let methods = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap()
        .attr("__dict__")
        .unwrap();
    for name in ["_prepare_claim", "_commit_claim"] {
        let method = methods.method("get", &[&py.text(name).unwrap()]).unwrap();
        let bound = builtins.method("isinstance", &[&method, &wrapped]).unwrap();
        assert!(bound.truth().unwrap(), "{name} is not gated");
    }
    run(&py, &namespace, VERBS);
    assert_eq!(
        ask(
            &py,
            &namespace,
            json!({"keys":["demo:BARE"], "path":"hand"})
        ),
        Ok(
            json!({"refused":"needs_spec: demo:BARE: docs/specs/BARE.md is not on main",
            "notices":[]})
        )
    );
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

const SCENARIO: &str = r#"
from plangraph.keeper import api_routes
from plangraph.keeper.errors import Refused

def records():
    rows = store.conn.execute(
        "SELECT key, code, msg FROM audit_log WHERE action='spec_gate' ORDER BY id").fetchall()
    return [tuple(row) for row in rows]

def gate(**body):
    return api_routes.ROUTER_VERBS["spec_gate"](store, lead, body, None)

def start(path, *names):
    return gate(path=path, keys=["demo:" + name for name in names])

def refused(key, code):
    try:
        store.claim(lead, "demo:" + key)
    except Refused as error:
        assert error.code == code, error
        assert "demo:" + key in error.msg, error
        return error.msg
    raise AssertionError(key + " was claimed")

# Defining and planning an item without a spec stays allowed.
lanes = ["BARE", "READY", "NOPE", "BATCH", "HAND", "BLIND", "DARK"]
define(lanes)
assert records() == []

# Notice is the default: the start goes on and is counted once, a whole packet is not.
assert store.claim(lead, "demo:BARE")["epoch"] == 1
assert store.claim(lead, "demo:READY")["epoch"] == 1
missing = "docs/specs/BARE.md is not on main"
assert records() == [("demo:BARE", "needs_spec", "path=claim mode=notice " + missing)]
# A claim that is live, and an item without a writer, are never asked.
assert start("spawner", "BARE", "ASK") == {"refused": None, "notices": []}
assert len(records()) == 1

settings["repos"]["demo"]["spec_gate"] = "refuse"
assert "docs/specs/NOPE.md is not on main" in refused("NOPE", "needs_spec")
assert records()[-1][2].startswith("path=claim mode=refuse ")
assert start("hand", "HAND", "BARE") == {
    "refused": "needs_spec: demo:HAND: docs/specs/HAND.md is not on main", "notices": []}
assert records()[-1] == ("demo:HAND", "needs_spec",
                         "path=hand mode=refuse docs/specs/HAND.md is not on main")
batch = store.claim_batch(lead, ["demo:BATCH", "demo:BARE"])
rows = {row["key"]: row for row in batch["results"]}
assert rows["demo:BATCH"]["error"] == "needs_spec", batch
# A claim to write or refresh the spec is never refused, and the writer then starts.
assert gate(claim_for_spec="demo:NOPE")["epoch"] == 1
assert start("spawner", "NOPE")["refused"] is None
assert refused("BATCH", "needs_spec")

# An unreadable main is its own word: refused only in refuse mode.
settings["repos"]["demo"]["ref"] = "no-such-main"
store.ctx = {"git": GitAdapter(settings["repos"])}
assert "unreadable" in refused("BLIND", "unknown")
del settings["repos"]["demo"]["spec_gate"]
told = start("spawner", "DARK")
assert told["refused"] is None and told["notices"][0].startswith("unknown: demo:DARK: "), told
assert store.claim(lead, "demo:BLIND")["epoch"] == 1

report = gate(report_hours=24)
assert report["demo"]["needs_spec"] == {"starts": 5, "keys": [
    "demo:BARE", "demo:NOPE", "demo:HAND", "demo:BATCH"]}, report
assert report["demo"]["unknown"] == {"starts": 3, "keys": ["demo:BLIND", "demo:DARK"]}, report
advance(25 * 3600)
assert gate(report_hours=24) == {}
"#;
