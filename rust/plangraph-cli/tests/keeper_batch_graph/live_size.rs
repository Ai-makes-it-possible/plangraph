//! Count statements, materialized rows, and graph rows for a representative HTTP batch.
use super::{
    fixture, http, install, postgres,
    profile::write_profile,
    reader::Reader,
    request_timing::{self, milliseconds},
};
use pyo3::{prelude::*, types::PyCFunction};
use serde_json::{json, Value};
use std::{
    ops::Range,
    sync::{Arc, Mutex},
    time::Instant,
};

const ITEMS: usize = 6_721;
const CHANGES: usize = 12;
const STATEMENTS_PER_CHANGE: usize = 26;
const ROWS_PER_CHANGE: usize = 128;
const LOCK_HOLD_LIMIT_MS: u64 = 1_000;

/// Bound SQL and graph work on a live-size PostgreSQL graph.
pub(crate) fn live_size_mixed_batch_bounds_locked_work() {
    postgres(
        module_path!(),
        "live_size_mixed_batch_bounds_locked_work",
        |py| {
            install(py).unwrap();
            exercise(py).unwrap();
        },
    );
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
    graph_rows: usize,
    micros: u128,
}

#[derive(Default)]
struct BatchTrace {
    statements: Range<usize>,
    ops: Vec<OpTrace>,
}

/// Record the whole operation loop, including SQL outside the guarded calls.
fn trace_ops(
    store: &Bound<'_, PyAny>,
    writer: &fixture::Counted<'_>,
) -> PyResult<Arc<Mutex<BatchTrace>>> {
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
    let trace = Arc::new(Mutex::new(BatchTrace::default()));
    let operations = Arc::clone(&trace);
    let observed = Arc::clone(&writer.observed);
    let execute = store.getattr("_execute_ops")?.unbind();
    let batch = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let first = observed.lock().unwrap().statements.len();
        let result = execute.bind(args.py()).call(args, kwargs);
        let last = observed.lock().unwrap().statements.len();
        operations.lock().unwrap().statements = first..last;
        result.map(Bound::unbind)
    })?;
    store.setattr("_execute_ops", batch)?;
    let operations = Arc::clone(&trace);
    let guarded = store.getattr("_guarded_op")?.unbind();
    let op = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        *graph_rows.lock().unwrap() = 0;
        let started = Instant::now();
        let result = guarded.bind(args.py()).call(args, kwargs);
        operations.lock().unwrap().ops.push(OpTrace {
            graph_rows: *graph_rows.lock().unwrap(),
            micros: started.elapsed().as_micros(),
        });
        result.map(Bound::unbind)
    })?;
    store.setattr("_guarded_op", op)?;
    Ok(trace)
}

/// Attribute the full guarded loop to the observed savepoint-to-release intervals.
fn work_per_op(trace: &BatchTrace, observed: &fixture::Observed) -> (usize, usize) {
    let mut next = trace.statements.start;
    assert_eq!(trace.ops.len(), CHANGES);
    let changes = observed.changes.within(&trace.statements);
    assert_eq!(changes.len(), CHANGES);
    let mut maxima = (0, 0);
    for (index, (op, work)) in trace.ops.iter().zip(changes).enumerate() {
        assert_eq!(
            next, work.statements.start,
            "unattributed operation statements"
        );
        let stmts = &observed.statements[work.statements.clone()];
        let sql_rows = stmts.iter().map(|stmt| stmt.rows).sum::<usize>();
        eprintln!(
            "op={} us={} statements={} sql_rows={} graph_rows={}",
            index + 1,
            op.micros,
            stmts.len(),
            sql_rows,
            op.graph_rows
        );
        maxima.0 = maxima.0.max(stmts.len());
        maxima.1 = maxima.1.max(sql_rows + op.graph_rows);
        next = work.statements.end;
    }
    assert_eq!(
        next, trace.statements.end,
        "unattributed operation statements"
    );
    maxima
}

/// Run the HTTP request with a committed read view and report all locked statements.
fn exercise(py: Python<'_>) -> PyResult<()> {
    let database = fixture::Database::new(py)?;
    let raw = &database.conn;
    let token = fixture::router_token(raw)?;
    seed(raw)?;
    let lock = request_timing::lock(py)?;
    let writer = fixture::Counted::observe(raw, Some(&lock), true)?;
    let store = fixture::store(raw)?;
    let trace = trace_ops(&store, &writer)?;
    let reader = Reader::new(&database, &lock)?;
    let handler = http::make_handler(&store, &lock, &database.schema, reader.open.as_any())?;
    let body = json!({"ops": operations(), "base_seq": 46900});
    let profile = std::env::var_os("BATCH_FIXTURE_PROFILE")
        .map(|path| -> PyResult<_> {
            let profile = py.import("cProfile")?.getattr("Profile")?.call0()?;
            profile.call_method0("enable")?;
            Ok((profile, path))
        })
        .transpose()?;
    let unprofiled = profile.is_none();
    let outcome = request_timing::measure(&handler, &lock, &body, &token);
    if let Some((profile, path)) = profile {
        profile.call_method0("disable")?;
        write_profile(&profile, path)?;
    }
    let (reply, timing) = outcome?;
    println!(
        "lock_hold_ms={:.3} initial_hold_ms={:.3} reacquired_hold_ms={:.3} before_lock_ms={:.3} snapshot_ms={:.3} response_ms={:.3} operations={CHANGES} items={ITEMS}",
        milliseconds(timing.lock_hold_ns),
        milliseconds(timing.initial_hold_ns),
        milliseconds(timing.reacquired_hold_ns),
        milliseconds(timing.before_lock_ns),
        milliseconds(timing.snapshot_ns),
        milliseconds(timing.response_ns),
    );
    eprintln!("reply={reply}");
    let observed = writer.observed.lock().unwrap();
    let maxima = work_per_op(&trace.lock().unwrap(), &observed);
    reader.verify(1, |statements| print_statements("reader", statements));
    print_statements("writer", &observed.statements);
    assert_native_update(&observed.statements);
    let (locked, locked_rows) = observed
        .statements
        .iter()
        .filter(|stmt| stmt.locked)
        .fold((0, 0), |(count, rows), stmt| (count + 1, rows + stmt.rows));
    assert_eq!(reply["applied"].as_u64(), Some(CHANGES as u64));
    assert!(maxima.0 <= STATEMENTS_PER_CHANGE && locked <= CHANGES * STATEMENTS_PER_CHANGE
        && maxima.1 <= ROWS_PER_CHANGE && locked_rows <= CHANGES * ROWS_PER_CHANGE,
        "measured max statements and rows {maxima:?}, locked statements {locked}, locked SQL rows {locked_rows}; budgets {STATEMENTS_PER_CHANGE}, {ROWS_PER_CHANGE}");
    if unprofiled {
        assert!(
            request_timing::within_limit(timing.lock_hold_ns, LOCK_HOLD_LIMIT_MS),
            "live-size batch held the HTTP lock for {:.3} ms",
            milliseconds(timing.lock_hold_ns)
        );
    }
    Ok(())
}

/// Check a rewrite that only the native writer hook can produce.
fn assert_native_update(statements: &[fixture::Statement]) {
    assert!(
        statements
            .iter()
            .any(|stmt| { stmt.locked && fixture::is_native_item_update(&stmt.sql) }),
        "writer did not execute a native batch UPDATE with RETURNING"
    );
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
