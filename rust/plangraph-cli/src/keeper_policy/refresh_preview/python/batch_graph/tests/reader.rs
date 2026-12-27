//! Observe every independent reader opened by a request.
use super::fixture;
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

type Observations = Arc<Mutex<fixture::Observed>>;

pub(super) struct Reader<'py> {
    pub(super) schema: Bound<'py, PyAny>,
    pub(super) open: Bound<'py, PyCFunction>,
    observed: Arc<Mutex<Vec<Observations>>>,
}

impl<'py> Reader<'py> {
    /// Open a fresh read Store through the backend's read context on every call.
    pub(super) fn new(
        raw: &Bound<'py, PyAny>,
        lock: &Bound<'py, PyAny>,
        path: &Path,
        postgres: bool,
    ) -> PyResult<Self> {
        let py = raw.py();
        let schema = if postgres {
            raw.getattr("schema")?
        } else {
            "fixture".into_pyobject(py)?.into_any()
        };
        let observed = Arc::new(Mutex::new(Vec::new()));
        let label = schema.clone().unbind();
        let path = path.to_owned();
        let measured = Arc::clone(&observed);
        let lock = lock.clone().unbind();
        let open = PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let scope = if postgres {
                let options = PyDict::new(py);
                options.set_item("schema", label.bind(py))?;
                py.import("plangraph.keeper.db")?.call_method(
                    "read_transaction",
                    (&path,),
                    Some(&options),
                )?
            } else {
                let conn = fixture::connect_sqlite(py, &path)?;
                py.import("contextlib")?.call_method1("closing", (conn,))?
            };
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
            schema,
            open,
            observed,
        })
    }

    /// Check the complete read work, including readers that were discarded.
    pub(super) fn verify(&self, visit: impl Fn(&[fixture::Statement])) {
        let observed = self.observed.lock().unwrap();
        let mut reads = 0;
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
            reads += read.counts.items;
        }
        assert_eq!(reads, 1, "whole item reads across all committed readers");
    }
}
