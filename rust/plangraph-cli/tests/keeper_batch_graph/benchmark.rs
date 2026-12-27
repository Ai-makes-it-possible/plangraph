//! Measure the mixed batch with counters on the actual SQL calls.
use super::{
    fixture, http,
    profile::{lock_hold_profile_path, write_profile},
    reader::Reader,
};
use pyo3::{exceptions::PyValueError, prelude::*, types::PyCFunction};
use serde_json::{json, Value};
use std::{
    ops::Range,
    sync::{Arc, Mutex},
    time::Instant,
};

struct PhaseReading {
    ms: f64,
    statements: Range<usize>,
}

type Phase = Arc<Mutex<Option<PhaseReading>>>;

/// An undersized sample must fail before it opens or seeds a database.
pub(crate) fn rejects_an_undersized_fixture_before_seeding() {
    Python::attach(|py| {
        let error =
            run_with_database(py, 1, 1, || panic!("opened an undersized fixture")).unwrap_err();
        assert!(error.is_instance_of::<PyValueError>(py));
    });
}

/// Time one of the existing batch phases without changing its outcome.
fn phase(store: &Bound<'_, PyAny>, name: &str, writer: &fixture::Counted<'_>) -> PyResult<Phase> {
    let original = store.getattr(name)?.unbind();
    let elapsed = Phase::default();
    let record = Arc::clone(&elapsed);
    let observed = Arc::clone(&writer.observed);
    let observe = PyCFunction::new_closure(store.py(), None, None, move |args, kwargs| {
        let first = observed.lock().unwrap().counts.sql;
        let started = Instant::now();
        let result = original.bind(args.py()).call(args, kwargs);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let last = observed.lock().unwrap().counts.sql;
        *record.lock().unwrap() = Some(PhaseReading {
            ms,
            statements: first..last,
        });
        result.map(Bound::unbind)
    })?;
    store.setattr(name, observe)?;
    Ok(elapsed)
}

/// Measure one disposable fixture with enough lanes for all changes.
pub(super) fn run(py: Python<'_>, n: usize, groups: usize) -> PyResult<Value> {
    run_with_database(py, n, groups, || fixture::Database::new(py))
}

/// Check the workload dimensions before creating its schema.
fn run_with_database<'py>(
    py: Python<'py>,
    n: usize,
    groups: usize,
    open: impl FnOnce() -> PyResult<fixture::Database<'py>>,
) -> PyResult<Value> {
    if groups == 0 || groups > n.saturating_sub(2) / 4 {
        return Err(PyValueError::new_err(format!(
            "batch fixture needs at least one group and 4 lane items per group plus 2 root items (items={n}, groups={groups})"
        )));
    }
    let database = open()?;
    let raw = &database.conn;
    let router = fixture::router(raw)?;
    fixture::seed(raw, n, groups)?;
    let counted = fixture::Counted::observe(raw, None, false)?;
    let store = fixture::store(raw)?;
    let mut ops = Vec::with_capacity(groups * 4);
    for i in 0..groups {
        let mut item = fixture::definition(&format!("X{i:04}"));
        item["under"] = json!(format!("demo:K{i:04}"));
        ops.extend([
            json!({"op":"edit", "key":format!("demo:K{:04}",i+groups),
                   "fields":{"depends_on":[format!("demo:K{:04}",i+3*groups)]}}),
            json!({"op":"create", "item":item}),
            json!({"op":"cancel", "key":format!("demo:K{:04}",i+2*groups), "reason":"Fixture retired"}),
            json!({"op":"priority", "key":format!("demo:K{:04}",i+3*groups), "priority":3}),
        ]);
    }
    let changes = phase(&store, "_execute_ops", &counted)?;
    let validation = phase(&store, "_final_validation", &counted)?;
    let lock = py.import("threading")?.call_method0("RLock")?;
    let reader = Reader::new(&database, &lock)?;
    let handler = http::make_handler(&store, &lock, &database.schema, reader.open.as_any())?;
    let body = fixture::payload(py, json!({"ops":ops}))?;
    let (result, timing) = http::measured_request(&handler, &lock, body, router)?;
    assert_eq!(
        result
            .get_item(0)?
            .get_item("applied")?
            .extract::<usize>()?,
        ops.len()
    );
    let read = reader.verify(1, |_| {});
    let observed = counted.observed.lock().unwrap();
    assert!(observed.counts.reconciliations <= 1);
    let changes = changes.lock().unwrap();
    let changes = changes.as_ref().expect("batch executed its operations");
    let validation = validation.lock().unwrap().as_ref().map(|phase| phase.ms);
    let per_change = observed.changes.within(&changes.statements);
    assert_eq!(per_change.len(), ops.len());
    let ms = |later: Instant, earlier| later.duration_since(earlier).as_secs_f64() * 1000.0;
    let sql = read.sql + observed.counts.sql;
    Ok(json!({
        "ops": ops.len(), "sql": sql,
        "reconciliations": observed.counts.reconciliations,
        "items": read.items + observed.counts.items, "edges": read.edges + observed.counts.edges,
        "per_op": sql as f64 / ops.len() as f64,
        "statements_per_change": [per_change.iter().map(|op| op.statements.len()).min(), per_change.iter().map(|op| op.statements.len()).max()],
        "max_item_reads_per_change": per_change.iter().map(|op| op.items).max(),
        "max_edge_reads_per_change": per_change.iter().map(|op| op.edges).max(),
        "before_lock_ms": timing.before_lock_ms,
        "changes_ms": changes.ms, "final_ms": validation,
        "commit_ms": ms(observed.commit.unwrap(), observed.committing.unwrap()),
        "tx_ms": ms(observed.commit.unwrap(), observed.begin.unwrap()),
        "hold_ms": timing.lock_hold_ms,
    }))
}

/// Run the large fixture at the default or operator-selected sample size.
pub(super) fn sample(py: Python<'_>) -> PyResult<Value> {
    let size = |name, default| {
        std::env::var(name)
            .ok()
            .map_or(default, |value| value.parse().unwrap())
    };
    run(
        py,
        size("BATCH_FIXTURE_ITEMS", 3400),
        size("BATCH_FIXTURE_GROUPS", 100),
    )
}

/// Profile a separate sample so instrumentation cannot skew the timed runs.
pub(super) fn profile(py: Python<'_>) -> PyResult<()> {
    if let Some(path) = std::env::var_os("BATCH_FIXTURE_PROFILE") {
        let sample = PyCFunction::new_closure(py, None, None, |args, _| {
            self::sample(args.py()).map(|_| ())
        })?;
        let profiler = py.import("cProfile")?.getattr("Profile")?.call0()?;
        profiler.call_method1("runcall", (sample,))?;
        write_profile(&profiler, lock_hold_profile_path(path))?;
    }
    Ok(())
}
