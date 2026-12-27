// Disposable graph data and SQL observation for the embedded Keeper tests.
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};

#[path = "statements.rs"]
pub(super) mod statements;

/// Allow slow connection startup in the fixture while keeping database lock waits bounded.
pub(super) fn with_connect_timeout(py: Python<'_>, work: impl FnOnce()) -> PyResult<()> {
    let driver = py.import("psycopg")?;
    let connect = driver.getattr("connect")?.unbind();
    let connect = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let py = args.py();
        let options = kwargs.cloned().unwrap_or_else(|| PyDict::new(py));
        options.set_item("connect_timeout", 30)?;
        connect
            .bind(py)
            .call(args, Some(&options))
            .map(Bound::unbind)
    })?;
    let patch = py
        .import("unittest.mock")?
        .getattr("patch")?
        .call_method1("object", (&driver, "connect", connect))?;
    super::in_context(&patch, || {
        work();
        Ok(())
    })
}

/// Own a migrated Keeper schema for one fixture graph.
pub(super) struct Database<'py> {
    pub(super) conn: Bound<'py, PyAny>,
    pub(super) schema: Bound<'py, PyAny>,
    pub(super) path: PathBuf,
    _root: tempfile::TempDir,
}

impl<'py> Database<'py> {
    /// Create a schema derived from a unique temporary Keeper path.
    pub(super) fn new(py: Python<'py>) -> PyResult<Self> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("keeper.db");
        let options = PyDict::new(py);
        options.set_item("create", true)?;
        let conn =
            py.import("plangraph.keeper.db")?
                .call_method("open_db", (&path,), Some(&options))?;
        let schema = conn.getattr("schema")?;
        Ok(Self {
            conn,
            schema,
            path,
            _root: root,
        })
    }

    /// Open a second writer in the same schema.
    pub(super) fn connect(&self) -> PyResult<Bound<'py, PyAny>> {
        let py = self.conn.py();
        let options = PyDict::new(py);
        options.set_item("schema", &self.schema)?;
        py.import("plangraph.keeper.db")?
            .call_method("open_db", (&self.path,), Some(&options))
    }
}

impl Drop for Database<'_> {
    /// Drop only the schema that this fixture created, then close its connection.
    fn drop(&mut self) {
        let result = (|| -> PyResult<()> {
            let py = self.conn.py();
            self.conn.call_method0("rollback")?;
            let sql = py.import("psycopg.sql")?;
            let identifier = sql.call_method1("Identifier", (&self.schema,))?;
            let drop = sql.call_method1("SQL", ("DROP SCHEMA {} CASCADE",))?;
            let statement = drop.call_method1("format", (identifier,))?;
            self.conn
                .getattr("_raw")?
                .call_method1("execute", (statement,))?;
            Ok(())
        })();
        let close = self.conn.call_method0("close");
        if !std::thread::panicking() {
            result.expect("drop the batch fixture schema");
            close.expect("close the batch fixture connection");
        }
    }
}

/// Seed the graph in a single Keeper write transaction.
pub(super) fn seed(conn: &Bound<'_, PyAny>, n: usize, groups: usize) -> PyResult<()> {
    conn.call_method1("execute", ("BEGIN IMMEDIATE",))?;
    let items = [("GOAL".to_owned(), "goal"), ("ROOT".to_owned(), "lane")];
    let lanes = (0..n - 2).map(|i| (format!("K{i:04}"), if i < groups { "gate" } else { "lane" }));
    for (key, kind) in items.into_iter().chain(lanes) {
        conn.call_method1(
            "execute",
            (
                "INSERT INTO items (key,project,id,kind,title,track,owner,done_criteria,\
             evidence_kinds,estimate_h) VALUES (?, 'demo', ?, ?, ?, 'T0', 'fixture', \
             'Fixture complete.', '[\"any\"]', 1)",
                (format!("demo:{key}"), &key, kind, &key),
            ),
        )?;
    }
    conn.call_method1(
        "execute",
        ("INSERT INTO edges(src,dst) VALUES ('demo:GOAL','demo:ROOT')",),
    )?;
    for i in 0..n - 2 {
        let parent = if (2 * groups..3 * groups).contains(&i) {
            format!("K{:04}", i - groups)
        } else {
            "ROOT".to_owned()
        };
        conn.call_method1(
            "execute",
            (
                "INSERT INTO edges(src,dst) VALUES (?,?)",
                (format!("demo:{parent}"), format!("demo:K{i:04}")),
            ),
        )?;
    }
    conn.call_method1("execute", ("COMMIT",))?;
    Ok(())
}

/// Use the same definition fields for benchmark and HTTP fixtures.
pub(super) fn definition(id: &str) -> Value {
    json!({
        "project": "demo", "id": id, "title": id, "kind": "lane", "track": "T0",
        "owner": "fixture", "done_criteria": "Fixture complete.",
        "evidence_kinds": ["any"], "estimate_h": 1
    })
}

/// Authenticate the fixture's router through Keeper's real auth code.
pub(super) fn router<'py>(conn: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    conn.py()
        .import("plangraph.keeper.auth")?
        .call_method1("authenticate", (conn, router_token(conn)?))
}

/// Issue a router credential for the HTTP dispatcher to authenticate.
pub(super) fn router_token(conn: &Bound<'_, PyAny>) -> PyResult<String> {
    conn.py()
        .import("plangraph.keeper.auth")?
        .call_method1(
            "add_principal",
            (conn, "router", "router", Vec::<String>::new()),
        )?
        .extract()
}

/// Convert fixture request data into Python without executing fixture source.
pub(super) fn payload(py: Python<'_>, value: Value) -> PyResult<Bound<'_, PyAny>> {
    py.import("json")?
        .call_method1("loads", (value.to_string(),))
}

/// Build a Store with the fixed fixture clock.
pub(super) fn store<'py>(conn: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = conn.py();
    let options = PyDict::new(py);
    let clock = PyCFunction::new_closure(py, None, None, |_, _| Ok::<_, PyErr>(1700000000))?;
    options.set_item("clock", clock)?;
    py.import("plangraph.keeper.store")?
        .getattr("Store")?
        .call((conn,), Some(&options))
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Counts {
    pub(super) sql: usize,
    pub(super) reconciliations: usize,
    pub(super) items: usize,
    pub(super) edges: usize,
    pub(super) locked_items: usize,
    pub(super) locked_edges: usize,
}

#[derive(Default)]
pub(super) struct Observed {
    pub(super) counts: Counts,
    pub(super) begin: Option<Instant>,
    pub(super) committing: Option<Instant>,
    pub(super) commit: Option<Instant>,
    pub(super) statements: Vec<Statement>,
    pub(super) changes: statements::ChangeMeter,
}

#[derive(Debug)]
pub(super) struct Statement {
    pub(super) sql: String,
    pub(super) rows: usize,
    pub(super) micros: u128,
    pub(super) locked: bool,
    pub(super) source: String,
}

/// Detect the item UPDATE generated by the native writer adapter.
pub(super) fn is_native_item_update(sql: &str) -> bool {
    sql.starts_with("UPDATE items SET ") && sql.ends_with(" RETURNING key")
}

pub(super) struct Counted<'py> {
    pub(super) connection: Bound<'py, PyAny>,
    pub(super) observed: Arc<Mutex<Observed>>,
}

impl<'py> Counted<'py> {
    /// Observe adapter calls after the native batch hook has rewritten them.
    pub(super) fn install(py: Python<'_>) -> PyResult<()> {
        let class = py
            .import("plangraph.keeper.db_pg")?
            .getattr("PgConnection")?;
        if class.hasattr("_batch_test_observer_installed")? {
            return Ok(());
        }
        let original = class.getattr("execute")?.unbind();
        let execute =
            PyCFunction::new_closure(py, None, None, move |args: &Bound<'_, PyTuple>, kwargs| {
                let py = args.py();
                let conn = args.get_item(0)?;
                if let Ok(observe) = conn.getattr("_batch_test_observe") {
                    return observe.call(args, kwargs).map(Bound::unbind);
                }
                original.bind(py).call(args, kwargs).map(Bound::unbind)
            })?;
        let original = class.getattr("execute")?;
        class.setattr("_batch_test_execute", original)?;
        let descriptor = py
            .import("functools")?
            .call_method1("partialmethod", (execute,))?;
        class.setattr("execute", descriptor)?;
        class.setattr("_batch_test_observer_installed", true)
    }

    /// Register the original connection for SQL and optional detailed tracing.
    pub(super) fn observe(
        conn: &Bound<'py, PyAny>,
        lock: Option<&Bound<'py, PyAny>>,
        trace: bool,
    ) -> PyResult<Self> {
        let py = conn.py();
        let lock = lock.cloned().map(Bound::unbind);
        let observed = Arc::new(Mutex::new(Observed::default()));
        let measurement = Arc::clone(&observed);
        let execute =
            PyCFunction::new_closure(py, None, None, move |args: &Bound<'_, PyTuple>, kwargs| {
                let original = args
                    .get_item(0)?
                    .get_type()
                    .getattr("_batch_test_execute")?;
                observe_execute(
                    &measurement,
                    lock.as_ref(),
                    trace,
                    args.get_item(1)?,
                    || original.call(args, kwargs),
                )
            })?;
        conn.setattr("_batch_test_observe", execute)?;
        Ok(Self {
            connection: conn.clone(),
            observed,
        })
    }
}

/// Count the actual statement and preserve the cursor data consumed by the Store.
fn observe_execute<'py>(
    measurement: &Mutex<Observed>,
    lock: Option<&Py<PyAny>>,
    trace: bool,
    statement: Bound<'py, PyAny>,
    run: impl FnOnce() -> PyResult<Bound<'py, PyAny>>,
) -> PyResult<Py<PyAny>> {
    let py = statement.py();
    let sql = statement.extract::<String>()?;
    let locked = match lock {
        Some(lock) => lock.bind(py).call_method0("_is_owned")?.is_truthy()?,
        None => false,
    };
    let control = sql.trim().trim_end_matches(';').to_ascii_uppercase();
    measure(measurement, &sql, &control, locked);
    let started = Instant::now();
    let result = run();
    let statement = if trace {
        Some(Statement {
            sql,
            rows: match &result {
                Ok(cursor) => cursor.getattr("_rows")?.len()?,
                Err(_) => 0,
            },
            micros: started.elapsed().as_micros(),
            locked,
            source: sql_source(py)?,
        })
    } else {
        None
    };
    let mut observed = measurement.lock().unwrap();
    observed.statements.extend(statement);
    if control == "BEGIN IMMEDIATE" {
        observed.begin = Some(Instant::now());
    }
    if control == "COMMIT" {
        observed.commit = Some(Instant::now());
    }
    result.map(Bound::unbind)
}

/// Locate the Python caller without recording arguments or values from its frame.
fn sql_source(py: Python<'_>) -> PyResult<String> {
    let sys = py.import("sys")?;
    let Some(frame) = sys.call_method0("_getframe").ok() else {
        return Ok("native".into());
    };
    let path: String = frame.getattr("f_code")?.getattr("co_filename")?.extract()?;
    let line: usize = frame.getattr("f_lineno")?.extract()?;
    Ok(format!(
        "{}:{line}",
        path.rsplit('/').next().unwrap_or(&path)
    ))
}

/// Count graph reads and position-driven comparisons at the SQL boundary.
fn measure(measurement: &Mutex<Observed>, sql: &str, control: &str, locked: bool) {
    let (items, edges) = statements::full_reads(sql);
    let mut observed = measurement.lock().unwrap();
    let before = observed.counts;
    observed.counts.sql += 1;
    observed.counts.reconciliations +=
        usize::from(sql.contains("WITH prior_items AS MATERIALIZED"));
    observed.counts.items += items;
    observed.counts.edges += edges;
    if locked {
        observed.counts.locked_items += items;
        observed.counts.locked_edges += edges;
    }
    let after = observed.counts;
    observed.changes.observe(control, before, after);
    if control == "COMMIT" {
        observed.committing = Some(Instant::now());
    }
}

/// A change includes its savepoint, statements and release, even on an op refusal.
pub(crate) fn counts_savepoint_and_release_for_each_change() {
    use statements::{OP_RELEASE, OP_SAVEPOINT};
    let observed = Mutex::new(Observed::default());
    for sql in [
        "BEGIN IMMEDIATE",
        OP_SAVEPOINT,
        "SELECT pg_current_snapshot()::text",
        OP_RELEASE,
        OP_SAVEPOINT,
        "SELECT * FROM items",
        OP_RELEASE,
        OP_SAVEPOINT,
        OP_SAVEPOINT,
        "SELECT pg_current_snapshot()::text",
        OP_RELEASE,
        "SELECT * FROM edges",
        "ROLLBACK TO SAVEPOINT KEEPER_BATCH_OP",
        OP_RELEASE,
        "COMMIT",
    ] {
        measure(&observed, sql, sql, false);
    }
    let changes = observed.into_inner().unwrap().changes;
    assert_eq!(
        changes
            .within(&(4..14))
            .iter()
            .map(|op| (op.statements.clone(), op.items, op.edges))
            .collect::<Vec<_>>(),
        [(4..7, 1, 0), (7..14, 0, 1)]
    );
}

/// Mint an oversight grant through the same authority as a live request.
pub(super) fn oversight<'py>(
    raw: &Bound<'py, PyAny>,
    store: &Bound<'py, PyAny>,
    router: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = raw.py();
    py.import("os")?
        .getattr("environ")?
        .set_item("PG_OVERSIGHT_LIVE", "1")?;
    let auth = py.import("plangraph.keeper.auth")?;
    auth.call_method1("add_oversight_principal", (raw, "oversight", ["demo"]))?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("waives", ["oversight-live"])?;
    store.call_method(
        "add_decision",
        (router, "D-900", "operator", "Fixture grant"),
        Some(&kwargs),
    )?;
    kwargs.clear();
    kwargs.set_item("go_decision", "D-900")?;
    kwargs.set_item("reason", "Fixture grant")?;
    let token = store.call_method("mint_oversight_token", ("oversight",), Some(&kwargs))?;
    kwargs.clear();
    kwargs.set_item("now", store.call_method0("now")?)?;
    auth.call_method(
        "authenticate",
        (raw, token.get_item("token")?),
        Some(&kwargs),
    )
}
