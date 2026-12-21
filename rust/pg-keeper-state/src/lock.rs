//! Application guard for a caller-owned Keeper connection.
use pyo3::{prelude::*, types::PyString};

/// Check cancellation first and see the same uncommitted events as the caller's write.
pub(crate) fn assert_unlocked(conn: &Bound<'_, PyAny>, item: &Bound<'_, PyAny>) -> PyResult<()> {
    let key = || item.get_item("key");
    if item.get_item("state")?.eq("cancelled")? {
        return refused(&key()?, " is cancelled");
    }
    let row = conn
        .call_method1(
            "execute",
            (
                "SELECT 1 FROM events WHERE key=? AND type IN ('review_passed','closed_on_decision','answered') LIMIT 1",
                (key()?,),
            ),
        )?
        .call_method0("fetchone")?;
    if !row.is_none() {
        return refused(&key()?, " is DONE");
    }
    Ok(())
}

/// Preserve Keeper's exception type and Python's formatting of the item key.
fn refused(key: &Bound<'_, PyAny>, suffix: &str) -> PyResult<()> {
    let py = key.py();
    let message = PyString::new(py, "{}{}").call_method1("format", (key, suffix))?;
    let refused = py.import("plangraph.keeper.errors")?.getattr("Refused")?;
    Err(PyErr::from_value(refused.call1(("locked", message))?))
}
