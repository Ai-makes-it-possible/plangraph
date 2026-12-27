//! Count statements, materialized rows, and graph rows for a representative HTTP batch.
use super::{fixture, http, install, interpreter, interpreter_with};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

const ITEMS: usize = 6_721;
const CHANGES: usize = 12;
const STATEMENTS_PER_CHANGE: usize = 26;
const ROWS_PER_CHANGE: usize = 128;

type Observations = Arc<Mutex<fixture::Observed>>;

struct Reader<'py> {
    schema: Bound<'py, PyAny>,
    open: Bound<'py, PyCFunction>,
    observed: Arc<Mutex<Option<Observations>>>,
}

#[test]
/// Bound both SQL and graph work on the live-size in-process fixture.
fn live_size_mixed_batch_bounds_locked_work() {
    let Some(native) = interpreter(module_path!(), "live_size_mixed_batch_bounds_locked_work")
    else {
        return;
    };
    native.bind_store_rules().unwrap();
    install(&native).unwrap();
    Python::attach(|py| exercise(py, false)).unwrap();
}

#[test]
/// Check the same workload and budgets through PostgreSQL's adapter.
fn postgres_live_size_mixed_batch_bounds_locked_work() {
    let Some(dsn) = pg_worker_core::test_postgres::authorized_dsn() else {
        eprintln!("SKIP live-size Keeper fixture: no authorized Postgres test DSN");
        return;
    };
    let Some(native) = interpreter_with(
        module_path!(),
        "postgres_live_size_mixed_batch_bounds_locked_work",
        |child| {
            child.env("PG_DSN", dsn).env_remove("PG_SCHEMA");
        },
    ) else {
        return;
    };
    native.bind_store_rules().unwrap();
    install(&native).unwrap();
    Python::attach(|py| exercise(py, true)).unwrap();
}

/// Seed reviews, aliases, decision texts, and paths with both dependency and need edges.
fn seed(conn: &Bound<'_, PyAny>) -> PyResult<()> {
    fixture::seed(conn, ITEMS, 12)?;
    conn.call_method1("execute", ("BEGIN IMMEDIATE",))?;
    for sql in [
        "DELETE FROM edges WHERE src<>'demo:GOAL'",
        "INSERT INTO edges(src,dst) VALUES ('demo:ROOT','demo:K0000')",
        "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n<6718), branches(n,parent) AS (SELECT n,(n-1)/8 FROM numbers) INSERT INTO edges(src,dst) SELECT 'demo:K' || substr('000' || parent, length('000' || parent)-3, 4), 'demo:K' || substr('000' || n, length('000' || n)-3, 4) FROM branches",
        "UPDATE items SET description='Why: Capture the current state. How: Validate the example and record its result.',          note='Checked against D-17; follow up on the next review.',          source='D-17', created_at='2026-01-01T00:00:00Z', updated_at='2026-01-01T00:00:00Z'",
        "UPDATE items SET state='done', epoch=1, round=1 WHERE id LIKE 'K6%'",
        "INSERT INTO edges(src,dst) SELECT key,'demo:K6500' FROM items WHERE id LIKE 'K2%'",
        "WITH RECURSIVE numbers(n) AS (SELECT 0 UNION ALL SELECT n+1 FROM numbers WHERE n<171)          INSERT INTO aliases(old_key,new_key) SELECT 'demo:OLD' || n,          'demo:K' || substr('000' || n, length('000' || n)-3, 4) FROM numbers",
        "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n<992)          INSERT INTO decisions(id,ts,kind,text) SELECT 'D-' || n,'2026-01-01T00:00:00Z','operator',          'Keep the dependency and review agreement for the current work item.' FROM numbers",
        "WITH RECURSIVE numbers(n) AS (SELECT 0 UNION ALL SELECT n+1 FROM numbers WHERE n<46899)          INSERT INTO events(seq,ts,actor,role,key,type,payload,hash)          SELECT n+1,'2026-01-01T00:00:00Z','fixture','router',          'demo:K' || substr('000' || (n % 6719), length('000' || (n % 6719))-3, 4),          CASE WHEN n<6719 THEN 'item_created' WHEN n<14000 THEN 'item_defined'          WHEN n<17000 THEN 'review_verdict' WHEN n<21000 THEN 'claimed' ELSE 'priority_set' END,          '{\"fields\":[\"note\"],\"verdict\":\"pass\",\"epoch\":1,\"round\":1}', 'fixture' FROM numbers",
    ] {
        conn.call_method1("execute", (sql,))?;
    }
    conn.call_method1("execute", ("COMMIT",))?;
    Ok(())
}

/// Mix notes, premise edits, creates with needs, and explicit dependency links.
fn operations() -> Vec<Value> {
    (0..3)
        .flat_map(|i| {
            let mut item = fixture::definition(&format!("NEW{i}"));
            item["under"] = json!(format!("demo:K{i:04}"));
            item["depends_on"] = json!(["K6500"]);
            item["description"] = json!("Why: Check the input. How: Record the result.");
            [
                json!({"op":"edit", "key":format!("demo:OLD{}", 12+i), "fields":{"append_note":"Fixture note"}}),
                json!({"op":"edit", "key":format!("demo:K{:04}", 15+i), "fields":{"description":"Why: Document the current premise. How: Verify it with the existing review."}}),
                json!({"op":"create", "item":item}),
                json!({"op":"add_dep", "key":format!("demo:K{:04}", 18+i), "dep":format!("NEW{i}")}),
            ]
        })
        .collect()
}

#[derive(Default)]
struct OpTrace {
    first: usize,
    last: usize,
    graph_rows: usize,
    micros: u128,
}

/// Attribute graph rows lent to each op, and retain the statement range for that op.
fn trace_ops(
    store: &Bound<'_, PyAny>,
    writer: &fixture::Counted<'_>,
) -> PyResult<Arc<Mutex<Vec<OpTrace>>>> {
    let py = store.py();
    let graph_rows = Arc::new(Mutex::new(0usize));
    let rows = Arc::clone(&graph_rows);
    let all_items = store.getattr("_all_items")?.unbind();
    let all = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let result = all_items.bind(args.py()).call(args, kwargs)?;
        *rows.lock().unwrap() += result.len()?;
        Ok::<_, PyErr>(result.unbind())
    })?;
    store.setattr("_all_items", all)?;
    let ops = Arc::new(Mutex::new(Vec::new()));
    let trace = Arc::clone(&ops);
    let observed = Arc::clone(&writer.observed);
    let guarded = store.getattr("_guarded_op")?.unbind();
    let op = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let first = observed.lock().unwrap().statements.len();
        *graph_rows.lock().unwrap() = 0;
        let started = Instant::now();
        let result = guarded.bind(args.py()).call(args, kwargs);
        trace.lock().unwrap().push(OpTrace {
            first,
            last: observed.lock().unwrap().statements.len(),
            graph_rows: *graph_rows.lock().unwrap(),
            micros: started.elapsed().as_micros(),
        });
        result.map(Bound::unbind)
    })?;
    store.setattr("_guarded_op", op)?;
    Ok(ops)
}

/// Supply a read Store independently from the writer for either backend.
fn reader<'py>(
    raw: &Bound<'py, PyAny>,
    lock: &Bound<'py, PyAny>,
    path: &Path,
    postgres: bool,
) -> PyResult<Reader<'py>> {
    let py = raw.py();
    let observed = Arc::new(Mutex::new(None));
    if postgres {
        let schema = raw.getattr("schema")?;
        let label = schema.clone().unbind();
        let path = path.to_owned();
        let measured = Arc::clone(&observed);
        let lock = lock.clone().unbind();
        let open = PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let options = PyDict::new(py);
            options.set_item("schema", label.bind(py))?;
            let scope = py.import("plangraph.keeper.db")?.call_method(
                "read_transaction",
                (&path,),
                Some(&options),
            )?;
            let manager = py.import("unittest.mock")?.call_method0("MagicMock")?;
            manager
                .getattr("__exit__")?
                .setattr("side_effect", scope.getattr("__exit__")?)?;
            let enter = scope.getattr("__enter__")?.unbind();
            let measured = Arc::clone(&measured);
            let lock = lock.clone_ref(py);
            let open = PyCFunction::new_closure(py, None, None, move |args, _| {
                let py = args.py();
                let read =
                    fixture::Counted::observe(&enter.bind(py).call0()?, Some(lock.bind(py)), true)?;
                *measured.lock().unwrap() = Some(read.observed);
                fixture::store(&read.connection).map(Bound::unbind)
            })?;
            manager.getattr("__enter__")?.setattr("side_effect", open)?;
            Ok::<_, PyErr>(manager.unbind())
        })?;
        return Ok(Reader {
            schema,
            open,
            observed,
        });
    }
    let read = fixture::connect_sqlite(py, path)?;
    let read = fixture::Counted::observe(&read, Some(lock), true)?;
    *observed.lock().unwrap() = Some(read.observed);
    let view = fixture::store(&read.connection)?.unbind();
    let open = PyCFunction::new_closure(py, None, None, move |args, _| {
        args.py()
            .import("contextlib")?
            .call_method1("nullcontext", (view.bind(args.py()),))
            .map(Bound::unbind)
    })?;
    Ok(Reader {
        schema: "fixture".into_pyobject(py)?.into_any(),
        open,
        observed,
    })
}

/// Run the HTTP request with a committed read view and report all locked statements.
fn exercise(py: Python<'_>, postgres: bool) -> PyResult<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("keeper.db");
    let raw = if postgres {
        let options = PyDict::new(py);
        options.set_item("create", true)?;
        py.import("plangraph.keeper.db")?
            .call_method("open_db", (&path,), Some(&options))?
    } else {
        let conn = fixture::open_sqlite(py, &path)?;
        conn.call_method1("execute", ("CREATE INDEX idx_events_key ON events(key)",))?;
        conn.call_method1("execute", ("CREATE INDEX idx_events_type ON events(type)",))?;
        conn
    };
    let router = fixture::router(&raw)?;
    seed(&raw)?;
    let lock = py.import("threading")?.call_method0("RLock")?;
    let writer = fixture::Counted::observe(&raw, Some(&lock), true)?;
    let store = fixture::store(&writer.connection)?;
    let trace = trace_ops(&store, &writer)?;
    let reader = reader(&raw, &lock, &path, postgres)?;
    let handler = http::make_handler(&store, &lock, &reader.schema, reader.open.as_any())?;
    let body = fixture::payload(py, json!({"ops": operations(), "base_seq": 46900}))?;
    let profile = std::env::var_os("BATCH_FIXTURE_PROFILE")
        .map(|path| -> PyResult<_> {
            let profile = py.import("cProfile")?.getattr("Profile")?.call0()?;
            profile.call_method0("enable")?;
            Ok((profile, path))
        })
        .transpose()?;
    let outcome = http::timed_request(&handler, &lock, body, router);
    if let Some((profile, path)) = profile {
        profile.call_method0("disable")?;
        profile.call_method1("dump_stats", (std::path::PathBuf::from(path),))?;
    }
    let reply = outcome?;
    let json: String = py
        .import("json")?
        .call_method1("dumps", (&reply.get_item(0)?,))?
        .extract()?;
    eprintln!("reply={json}");
    raw.call_method0("close")?;
    let observed = writer.observed.lock().unwrap();
    let ops = trace.lock().unwrap();
    let mut maxima = (0, 0);
    for (index, op) in ops.iter().enumerate() {
        let stmts = &observed.statements[op.first..op.last];
        let rows = stmts.iter().map(|stmt| stmt.rows).sum::<usize>() + op.graph_rows;
        eprintln!(
            "op={} us={} statements={} sql_rows={} graph_rows={}",
            index + 1,
            op.micros,
            stmts.len(),
            rows - op.graph_rows,
            op.graph_rows
        );
        maxima.0 = maxima.0.max(stmts.len());
        maxima.1 = maxima.1.max(rows);
    }
    let read = reader
        .observed
        .lock()
        .unwrap()
        .take()
        .expect("opened the committed reader");
    let read = read.lock().unwrap();
    print_statements("reader", &read.statements);
    print_statements("writer", &observed.statements);
    assert_eq!(read.counts.items, 1);
    assert!(read.statements.iter().all(|stmt| !stmt.locked));
    let (locked, locked_rows) = observed
        .statements
        .iter()
        .filter(|stmt| stmt.locked)
        .fold((0, 0), |(count, rows), stmt| (count + 1, rows + stmt.rows));
    assert_eq!(
        reply.get_item(0)?.get_item("applied")?.extract::<usize>()?,
        CHANGES
    );
    assert!(maxima.0 <= STATEMENTS_PER_CHANGE && locked <= CHANGES * STATEMENTS_PER_CHANGE
        && maxima.1 <= ROWS_PER_CHANGE && locked_rows <= CHANGES * ROWS_PER_CHANGE,
        "measured max statements and rows {maxima:?}, locked statements {locked}, locked SQL rows {locked_rows}; budgets {STATEMENTS_PER_CHANGE}, {ROWS_PER_CHANGE}");
    Ok(())
}

/// Print every statement together with its result size and elapsed time.
fn print_statements(label: &str, statements: &[fixture::Statement]) {
    for (index, stmt) in statements.iter().enumerate() {
        eprintln!(
            "{label} statement={index} locked={} us={} rows={} {} {}",
            stmt.locked, stmt.micros, stmt.rows, stmt.source, stmt.sql
        );
    }
}
