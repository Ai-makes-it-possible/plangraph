//! Observe every independent reader opened by a request.
use super::fixture;
use pyo3::{
    exceptions::PyAssertionError,
    prelude::*,
    types::{PyCFunction, PyDict},
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

type Observations = Arc<Mutex<fixture::Observed>>;

#[derive(Default)]
struct Lifecycle {
    opens: usize,
    locked: Vec<&'static str>,
}

pub(super) struct Reader<'py> {
    pub(super) open: Bound<'py, PyCFunction>,
    lifecycle: Arc<Mutex<Lifecycle>>,
    observed: Arc<Mutex<Vec<Observations>>>,
}

impl<'py> Reader<'py> {
    /// Open a fresh read Store in a PostgreSQL read-only transaction on every call.
    pub(super) fn new(
        database: &fixture::Database<'py>,
        lock: &Bound<'py, PyAny>,
    ) -> PyResult<Self> {
        let py = lock.py();
        let options = PyDict::new(py);
        options.set_item("schema", &database.schema)?;
        options.set_item("dsn", &database.dsn)?;
        Self::watch(lock, database.path.clone(), options)
    }

    /// Observe opening and entering even when no SQL is issued on the resulting Store.
    fn watch(
        lock: &Bound<'py, PyAny>,
        path: PathBuf,
        options: Bound<'py, PyDict>,
    ) -> PyResult<Self> {
        let py = lock.py();
        let lifecycle = Arc::new(Mutex::new(Lifecycle::default()));
        let attempted = Arc::clone(&lifecycle);
        let observed = Arc::new(Mutex::new(Vec::new()));
        let options = options.unbind();
        let measured = Arc::clone(&observed);
        let lock = lock.clone().unbind();
        let open = PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            attempted.lock().unwrap().opens += 1;
            require_unlocked(lock.bind(py), &attempted, "opened under the HTTP lock")?;
            let scope = py.import("plangraph.keeper.db")?.call_method(
                "read_transaction",
                (&path,),
                Some(options.bind(py)),
            )?;
            let manager = py.import("unittest.mock")?.call_method0("MagicMock")?;
            manager
                .getattr("__exit__")?
                .setattr("side_effect", scope.getattr("__exit__")?)?;
            let enter = scope.getattr("__enter__")?.unbind();
            let measured = Arc::clone(&measured);
            let attempted = Arc::clone(&attempted);
            let lock = lock.clone_ref(py);
            let open = PyCFunction::new_closure(py, None, None, move |args, _| {
                let py = args.py();
                require_unlocked(lock.bind(py), &attempted, "entered under the HTTP lock")?;
                let read =
                    fixture::Counted::observe(&enter.bind(py).call0()?, Some(lock.bind(py)), true)?;
                measured.lock().unwrap().push(read.observed);
                fixture::store(&read.connection).map(Bound::unbind)
            })?;
            manager.getattr("__enter__")?.setattr("side_effect", open)?;
            Ok::<_, PyErr>(manager.unbind())
        })?;
        Ok(Self {
            open,
            lifecycle,
            observed,
        })
    }

    /// Check the complete read work, including readers that were discarded.
    pub(super) fn verify(
        &self,
        expected_reads: usize,
        visit: impl Fn(&[fixture::Statement]),
    ) -> fixture::Counts {
        let lifecycle = self.lifecycle.lock().unwrap();
        assert!(
            lifecycle.locked.is_empty(),
            "committed reader {:?}",
            lifecycle.locked
        );
        let observed = self.observed.lock().unwrap();
        let mut counts = fixture::Counts::default();
        for (index, read) in observed.iter().enumerate() {
            let read = read.lock().unwrap();
            visit(&read.statements);
            assert!(
                read.counts.locked_items == 0
                    && read.counts.locked_edges == 0
                    && read.statements.iter().all(|stmt| !stmt.locked),
                "committed reader {} ran SQL under the HTTP lock",
                index + 1
            );
            counts.sql += read.counts.sql;
            counts.items += read.counts.items;
            counts.edges += read.counts.edges;
        }
        assert_eq!(
            (counts.items, counts.edges),
            (expected_reads, expected_reads),
            "whole graph reads across all committed readers"
        );
        counts
    }

    /// Check the number of read views opened even when no SQL was issued.
    pub(super) fn verify_opens(&self, expected: usize) {
        assert_eq!(self.lifecycle.lock().unwrap().opens, expected);
    }
}

/// Fail before calling the database and retain the violation if prefetch catches the error.
fn require_unlocked(
    lock: &Bound<'_, PyAny>,
    lifecycle: &Mutex<Lifecycle>,
    violation: &'static str,
) -> PyResult<()> {
    if lock.call_method0("_is_owned")?.is_truthy()? {
        lifecycle.lock().unwrap().locked.push(violation);
        return Err(PyAssertionError::new_err(violation));
    }
    Ok(())
}

/// The reader factory runs within the unlocked gap.
pub(crate) fn opens_the_reader_without_the_http_lock() {
    super::with_python(|py| check_lifecycle(py, false).unwrap());
}

/// Entering an already-opened reader also runs within the unlocked gap.
pub(crate) fn enters_the_transaction_without_the_http_lock() {
    super::with_python(|py| check_lifecycle(py, true).unwrap());
}

/// Exercise the lifecycle through the real read transaction with a socket-free driver.
fn check_lifecycle(py: Python<'_>, enter: bool) -> PyResult<()> {
    let lock = py.import("threading")?.call_method0("RLock")?;
    let mock = py.import("unittest.mock")?;
    let pg = py.import("plangraph.keeper.db_pg")?;
    let driver = mock.call_method0("MagicMock")?;
    let connect = mock
        .getattr("patch")?
        .call_method1("object", (&pg, "_connect", &driver))?;
    let options = PyDict::new(py);
    options.set_item("schema", "k_fixture")?;
    options.set_item("dsn", "unused")?;
    rejects_locked_callback(&lock, &options, &connect, &driver, enter)?;
    let reader = Reader::watch(&lock, PathBuf::from("keeper.db"), options)?;
    let manager = enter.then(|| reader.open.call0()).transpose()?;
    let timing = py.import("plangraph.keeper.timing")?;
    let timer = timing.call_method1("RequestTimer", (&lock, "write"))?;
    super::in_context(&connect, || {
        super::in_context(&timer, || {
            let gap = timing.call_method1("outside_request_lock", (&lock,))?;
            super::in_context(&gap, || match manager {
                Some(manager) => super::in_context(&manager, || Ok(())),
                None => reader.open.call0().map(drop),
            })
        })
    })?;
    assert_eq!(
        driver.getattr("call_count")?.extract::<usize>()?,
        usize::from(enter)
    );
    reader.verify_opens(1);
    reader.verify(0, |_| {});
    Ok(())
}

/// Reject each lifecycle call while the HTTP lock is still owned.
fn rejects_locked_callback(
    lock: &Bound<'_, PyAny>,
    options: &Bound<'_, PyDict>,
    connect: &Bound<'_, PyAny>,
    driver: &Bound<'_, PyAny>,
    enter: bool,
) -> PyResult<()> {
    let py = lock.py();
    let db = py.import("plangraph.keeper.db")?;
    let mock = py.import("unittest.mock")?;
    let wraps = PyDict::new(py);
    wraps.set_item("wraps", db.getattr("read_transaction")?)?;
    let factory = mock.call_method("Mock", (), Some(&wraps))?;
    let patch = mock
        .getattr("patch")?
        .call_method1("object", (&db, "read_transaction", &factory))?;
    let reader = Reader::watch(lock, PathBuf::from("keeper.db"), options.clone())?;
    let error = super::in_context(&patch, || {
        let manager = enter.then(|| reader.open.call0()).transpose()?;
        super::in_context(connect, || {
            super::in_context(lock, || {
                assert!(lock.call_method0("_is_owned")?.is_truthy()?);
                match &manager {
                    Some(manager) => super::in_context(manager, || Ok(())),
                    None => reader.open.call0().map(drop),
                }
            })
        })
    })
    .expect_err("reader callback accepted the held HTTP lock");
    let violation = if enter {
        "entered under the HTTP lock"
    } else {
        "opened under the HTTP lock"
    };
    assert!(error.is_instance_of::<PyAssertionError>(py), "{error}");
    assert_eq!(error.value(py).str()?.to_str()?, violation);
    assert_eq!(reader.lifecycle.lock().unwrap().locked, [violation]);
    assert_eq!(
        factory.getattr("call_count")?.extract::<usize>()?,
        usize::from(enter)
    );
    driver.call_method0("assert_not_called")?;
    Ok(())
}
