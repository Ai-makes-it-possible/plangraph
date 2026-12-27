//! Observe every independent reader opened by a request.
use super::fixture;
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

type Observations = Arc<Mutex<fixture::Observed>>;

pub(super) struct Reader<'py> {
    pub(super) open: Bound<'py, PyCFunction>,
    opens: Arc<AtomicUsize>,
    observed: Arc<Mutex<Vec<Observations>>>,
}

impl<'py> Reader<'py> {
    /// Open a fresh read Store in a PostgreSQL read-only transaction on every call.
    pub(super) fn new(
        database: &fixture::Database<'py>,
        lock: &Bound<'py, PyAny>,
    ) -> PyResult<Self> {
        let py = lock.py();
        let opens = Arc::new(AtomicUsize::new(0));
        let attempted = Arc::clone(&opens);
        let observed = Arc::new(Mutex::new(Vec::new()));
        let label = database.schema.clone().unbind();
        let path = database.path.clone();
        let measured = Arc::clone(&observed);
        let lock = lock.clone().unbind();
        let open = PyCFunction::new_closure(py, None, None, move |args, _| {
            attempted.fetch_add(1, Ordering::Relaxed);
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
                measured.lock().unwrap().push(read.observed);
                fixture::store(&read.connection).map(Bound::unbind)
            })?;
            manager.getattr("__enter__")?.setattr("side_effect", open)?;
            Ok::<_, PyErr>(manager.unbind())
        })?;
        Ok(Self {
            open,
            opens,
            observed,
        })
    }

    /// Check the complete read work, including readers that were discarded.
    pub(super) fn verify(
        &self,
        expected_reads: usize,
        visit: impl Fn(&[fixture::Statement]),
    ) -> fixture::Counts {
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
        assert_eq!(self.opens.load(Ordering::Relaxed), expected);
    }
}
