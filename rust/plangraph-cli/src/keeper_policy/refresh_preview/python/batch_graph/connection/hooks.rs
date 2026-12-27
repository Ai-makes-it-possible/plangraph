//! Bind the writer hook to the original PostgreSQL connection or the in-process fixture.
use super::super::ACTIVE;
#[cfg(test)]
use super::BatchConnection;
#[cfg(test)]
use pyo3::types::{PyCFunction, PyString};
use pyo3::{
    prelude::*,
    types::{PyDict, PyTuple},
};
use std::sync::Arc;
#[cfg(test)]
impl BatchConnection {
    /// Install one execute callable on a proxy over the original DB connection.
    #[cfg(test)]
    pub(in super::super) fn proxy(
        self: &Arc<Self>,
        store: &Bound<'_, PyAny>,
    ) -> PyResult<Py<PyAny>> {
        let py = store.py();
        let proxy = store.getattr("_native_batch_connection_type")?.call0()?;
        proxy.setattr("_conn", self.conn.bind(py))?;
        let adapter = Arc::clone(self);
        let execute = PyCFunction::new_closure(py, None, None, move |args, _| {
            let sql = args.get_item(0)?.extract::<String>()?;
            let params = (args.len() > 1).then(|| args.get_item(1)).transpose()?;
            let run = |statement: &str, params: Option<&Bound<'_, PyAny>>| {
                let conn = adapter.conn.bind(args.py());
                if let Some(params) = params {
                    conn.call_method1("execute", (statement, params))
                        .map(Bound::unbind)
                } else {
                    conn.call_method1("execute", (statement,))
                        .map(Bound::unbind)
                }
            };
            let owner = ACTIVE.with(|scope| {
                scope
                    .borrow()
                    .as_ref()
                    .is_some_and(|(_, current)| Arc::ptr_eq(current, &adapter))
            });
            if owner {
                adapter.execute(args.py(), &sql, params.as_ref(), run)
            } else {
                run(&sql, params.as_ref())
            }
        })?;
        proxy.setattr("execute", execute)?;
        Ok(proxy.unbind())
    }
}
/// Observe only the selected Postgres writer on the batch's own thread.
pub(in super::super) fn postgres_execute(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let py = args.py();
    let conn = args.get_item(0)?;
    let adapter = ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .filter(|(_, adapter)| adapter.conn.bind(py).is(&conn))
            .map(|(_, adapter)| Arc::clone(adapter))
    });
    if let Some(adapter) = adapter {
        if args.len() > 1 && kwargs.is_none_or(PyDictMethods::is_empty) {
            let sql = args.get_item(1)?.extract::<String>()?;
            let params = (args.len() == 3).then(|| args.get_item(2)).transpose()?;
            return adapter.execute(py, &sql, params.as_ref(), |statement, params| {
                if let Some(params) = params {
                    original
                        .call1((&conn, statement, params))
                        .map(Bound::unbind)
                } else {
                    original.call1((&conn, statement)).map(Bound::unbind)
                }
            });
        }
    }
    original.call(args, kwargs).map(Bound::unbind)
}

/// Forward connection attributes that the batch does not replace.
#[cfg(test)]
pub(in super::super) fn proxy_type(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let forward = PyCFunction::new_closure(py, None, None, |args, _| {
        let name = args.get_item(1)?.cast_into::<PyString>()?;
        Ok::<_, PyErr>(args.get_item(0)?.getattr("_conn")?.getattr(name)?.unbind())
    })?;
    let methods = PyDict::new(py);
    let forward = py
        .import("functools")?
        .call_method1("partialmethod", (forward,))?;
    methods.set_item("__getattr__", forward)?;
    py.import("builtins")?.getattr("type")?.call1((
        "NativeBatchConnection",
        pyo3::types::PyTuple::empty(py),
        methods,
    ))
}
