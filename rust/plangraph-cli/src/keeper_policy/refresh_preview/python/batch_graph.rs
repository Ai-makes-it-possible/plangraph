//! Batch-local Keeper graph with database-backed refreshes.
mod baseline;
mod borrow;
mod connection;
mod delta;
mod graph;
mod request;

use super::Python as Interpreter;
use connection::BatchConnection;
use graph::Graph;
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use std::{cell::RefCell, sync::Arc};

type Hook = for<'py> fn(
    &Bound<'py, PyAny>,
    &Bound<'py, PyTuple>,
    Option<&Bound<'py, PyDict>>,
) -> PyResult<Py<PyAny>>;

#[cfg(test)]
mod tests;

thread_local! {
    static EARLY: RefCell<Option<Option<Graph>>> = const { RefCell::new(None) };
    static ACTIVE: RefCell<Option<(usize, Arc<BatchConnection>)>> = const { RefCell::new(None) };
}

/// Add the batch graph at the existing daemon bindings.
pub(super) fn install(interpreter: &Interpreter) -> super::Result<()> {
    Python::attach(|py| install_hooks(py, interpreter)).map_err(|error| error.to_string())
}

/// Keep the Python verbs and their exception/transaction boundaries.
fn install_hooks(py: Python<'_>, interpreter: &Interpreter) -> PyResult<()> {
    let store = py.import("plangraph.keeper.store")?.getattr("Store")?;
    if store.hasattr("_native_batch_connection_type")? {
        return Ok(());
    }
    let handler = py
        .import("plangraph.keeper.api")?
        .getattr("KeeperHandler")?;
    let timing = py.import("plangraph.keeper.timing")?;
    let postgres = py
        .import("plangraph.keeper.db_pg")?
        .getattr("PgConnection")?;
    let proxy = connection::proxy_type(interpreter, py)?;
    wrap(interpreter, &store, "_apply_ops", apply)?;
    wrap(interpreter, &store, "_prelock", prelock)?;
    wrap(interpreter, &store, "_all_items", all_items)?;
    wrap(interpreter, &store, "_build_items", request::read)?;
    borrow::install(interpreter, &store)?;
    baseline::install(interpreter, &store)?;
    wrap(interpreter, &handler, "_request_write", request::write)?;
    wrap(
        interpreter,
        &postgres,
        "execute",
        connection::postgres_execute,
    )?;
    request::install_timing(&timing)?;
    store.setattr("_native_batch_connection_type", proxy)
}

/// Bind a native callable with the same method and keyword conventions as the original.
fn wrap(
    interpreter: &Interpreter,
    class: &Bound<'_, PyAny>,
    name: &str,
    call: Hook,
) -> PyResult<()> {
    let py = class.py();
    let original = class.getattr(name)?.unbind();
    let native = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        call(original.bind(args.py()), args, kwargs)
    })?;
    class.setattr(name, descriptor(interpreter, &native)?)
}

/// Add the instance as the first positional argument when Python binds the method.
fn descriptor<'py>(
    interpreter: &Interpreter,
    native: &Bound<'py, PyCFunction>,
) -> PyResult<Bound<'py, PyAny>> {
    unsafe {
        Bound::from_owned_ptr_or_err(
            native.py(),
            (interpreter.0.instance_method)(native.as_ptr().cast()).cast(),
        )
    }
}

/// Limit the connection adapter to one invocation, including every rollback and error path.
fn apply(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let store = args.get_item(0)?;
    let conn = store.getattr("conn")?;
    if ACTIVE.with(|active| active.borrow().is_some())
        || conn.getattr("in_transaction")?.is_truthy()?
    {
        return original.call(args, kwargs).map(Bound::unbind);
    }
    let early = EARLY
        .with(|early| early.borrow_mut().as_mut().map(Option::take))
        .unwrap_or_else(|| Graph::committed(&store).ok().flatten());
    let adapter = Arc::new(BatchConnection::new(conn.clone().unbind(), early));
    ACTIVE.replace(Some((store.as_ptr() as usize, Arc::clone(&adapter))));
    let reply = original.call(args, kwargs);
    ACTIVE.take();
    if !store.getattr("conn")?.is(&conn) {
        store.setattr("conn", conn)?;
    }
    reply.map(Bound::unbind)
}

/// SQLite's connection methods are read-only attributes, so adapt the fixture store
/// only once its pre-lock work has finished. Postgres uses the per-thread hook.
fn prelock(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let result = original.call(args, kwargs)?;
    let store = args.get_item(0)?;
    if let Some(adapter) = active(&store) {
        if !adapter.postgres(store.py()) {
            store.setattr("conn", adapter.proxy(&store)?)?;
        }
    }
    Ok(result.unbind())
}

/// Hand out an independent graph snapshot; a caller can edit its reply freely.
fn all_items(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let store = args.get_item(0)?;
    if let Some(adapter) = active(&store) {
        if let Some(rows) = adapter.items(&store)? {
            return Ok(rows);
        }
    }
    original.call(args, kwargs).map(Bound::unbind)
}

/// Locate the graph for this thread's Store without retaining a thread-local borrow.
fn active(store: &Bound<'_, PyAny>) -> Option<Arc<BatchConnection>> {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .filter(|(id, _)| *id == store.as_ptr() as usize)
            .map(|(_, adapter)| Arc::clone(adapter))
    })
}
