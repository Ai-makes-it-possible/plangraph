//! Bind the writer hook to the original PostgreSQL connection.
use super::super::ACTIVE;
use pyo3::{
    prelude::*,
    types::{PyDict, PyTuple},
};
use std::sync::Arc;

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
