//! Measure the mixed batch with counters on the actual SQL calls.
use super::fixture;
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

type Phase = Arc<Mutex<Option<f64>>>;

/// A second writer's commit during the first attempt requires a fresh sample.
pub(super) fn retries_a_foreign_commit() {
    super::postgres(module_path!(), "retries_a_foreign_commit", |py| {
        fixture::Counted::install(py).unwrap();
        for mut inject in [false, true] {
            let mut quiet = false;
            retry_disturbed(|| {
                assert!(!quiet, "repeated an undisturbed sample");
                let database = fixture::Database::new(py)?;
                let conn = &database.conn;
                let counted = fixture::Counted::new(conn, None)?;
                conn.setattr("_batch_test_snapshot", fixture::snapshot(conn)?)?;
                conn.call_method1("execute", ("BEGIN IMMEDIATE",))?;
                conn.call_method1("execute", ("SELECT pg_current_xact_id()",))?;
                let first = std::mem::take(&mut inject);
                if first {
                    let foreign = database.connect()?;
                    foreign
                        .call_method1("execute", ("UPDATE schema_migrations SET name = name",))?;
                }
                conn.call_method1("execute", ("COMMIT",))?;
                quiet = !counted.observed.lock().unwrap().snapshot_moved.unwrap();
                assert!(!first || !quiet, "missed the foreign commit");
                Ok(quiet.then_some(()))
            })
            .unwrap();
        }
    });
}

/// Accept the first sample with an unchanged cluster snapshot.
fn retry_disturbed<T>(mut sample: impl FnMut() -> PyResult<Option<T>>) -> PyResult<T> {
    for _ in 0..5 {
        if let Some(record) = sample()? {
            return Ok(record);
        }
    }
    Err(PyRuntimeError::new_err("snapshot moved in all 5 samples"))
}

/// An undersized sample must fail before it opens or seeds a database.
pub(crate) fn rejects_an_undersized_fixture_before_seeding() {
    Python::attach(|py| {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("fixture.db");
        let error = run(py, &path, 1, 1).unwrap_err();
        assert!(error.is_instance_of::<PyValueError>(py));
        assert!(!path.exists());
    });
}

/// Time one of the existing batch phases without changing its outcome.
fn phase(store: &Bound<'_, PyAny>, name: &str) -> PyResult<Phase> {
    let original = store.getattr(name)?.unbind();
    let elapsed = Phase::default();
    let record = Arc::clone(&elapsed);
    let observe = PyCFunction::new_closure(store.py(), None, None, move |args, kwargs| {
        let started = Instant::now();
        let result = original.bind(args.py()).call(args, kwargs);
        *record.lock().unwrap() = Some(started.elapsed().as_secs_f64() * 1000.0);
        result.map(Bound::unbind)
    })?;
    store.setattr(name, observe)?;
    Ok(elapsed)
}

/// Measure a batch with a fresh schema for each disturbed attempt.
pub(super) fn run(py: Python<'_>, path: &Path, n: usize, groups: usize) -> PyResult<Value> {
    retry_disturbed(|| run_once(py, path, n, groups))
}

/// Measure one disposable fixture and report whether another transaction moved its snapshot.
fn run_once(py: Python<'_>, path: &Path, n: usize, groups: usize) -> PyResult<Option<Value>> {
    if groups == 0 || groups > n.saturating_sub(2) / 4 {
        return Err(PyValueError::new_err(format!(
            "batch fixture needs at least one group and 4 lane items per group plus 2 root items (items={n}, groups={groups})"
        )));
    }
    let database = fixture::Database::new_at(py, path.to_owned())?;
    let raw = database.conn.clone();
    let router = fixture::router(&raw)?;
    fixture::seed(&raw, n, groups)?;
    let counted = fixture::Counted::new(&raw, None)?;
    let store = fixture::store(&counted.connection)?;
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
    let per_change = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&per_change);
    let guarded = store.getattr("_guarded_op")?.unbind();
    let measured = Arc::clone(&counted.observed);
    let observe = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let before = measured.lock().unwrap().counts;
        let result = guarded.bind(args.py()).call(args, kwargs);
        let after = measured.lock().unwrap().counts;
        record.lock().unwrap().push((
            after.sql - before.sql,
            after.items - before.items,
            after.edges - before.edges,
        ));
        result.map(Bound::unbind)
    })?;
    store.setattr("_guarded_op", observe)?;
    let changes = phase(&store, "_execute_ops")?;
    let validation = phase(&store, "_final_validation")?;
    raw.setattr("_batch_test_snapshot", fixture::snapshot(&raw)?)?;
    let started = Instant::now();
    let lock = py.import("threading")?.call_method0("RLock")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("verb", "apply_ops")?;
    let timer = py.import("plangraph.keeper.timing")?.call_method(
        "RequestTimer",
        (lock, "write"),
        Some(&kwargs),
    )?;
    let result = super::in_context(&timer, || {
        store.call_method1("apply_ops", (&router, fixture::payload(py, json!(ops))?))
    })?;
    assert_eq!(result.get_item("applied")?.extract::<usize>()?, ops.len());
    let observed = counted.observed.lock().unwrap();
    let changes = *changes.lock().unwrap();
    let validation = *validation.lock().unwrap();
    let per_change = per_change.lock().unwrap();
    let ms = |later: Instant, earlier| later.duration_since(earlier).as_secs_f64() * 1000.0;
    (!observed.snapshot_moved.unwrap()).then(|| Ok(json!({
        "ops": ops.len(), "sql": observed.counts.sql,
        "items": observed.counts.items, "edges": observed.counts.edges,
        "per_op": observed.counts.sql as f64 / ops.len() as f64,
        "statements_per_change": [per_change.iter().map(|op| op.0).min(), per_change.iter().map(|op| op.0).max()],
        "max_item_reads_per_change": per_change.iter().map(|op| op.1).max(),
        "max_edge_reads_per_change": per_change.iter().map(|op| op.2).max(),
        "before_lock_ms": ms(observed.before.unwrap(), started),
        "changes_ms": changes, "final_ms": validation,
        "commit_ms": ms(observed.commit.unwrap(), observed.committing.unwrap()),
        "tx_ms": ms(observed.commit.unwrap(), observed.begin.unwrap()),
        "hold_ms": timer.getattr("hold_ms")?.extract::<u64>()?,
    }))).transpose()
}

/// Run the large fixture at the default or operator-selected sample size.
pub(super) fn sample(py: Python<'_>) -> PyResult<Value> {
    let size = |name, default| {
        std::env::var(name)
            .ok()
            .map_or(default, |value| value.parse().unwrap())
    };
    let temp = tempfile::tempdir()?;
    run(
        py,
        &temp.path().join("fixture.db"),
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
        profiler.call_method1("dump_stats", (std::path::PathBuf::from(path),))?;
    }
    Ok(())
}
