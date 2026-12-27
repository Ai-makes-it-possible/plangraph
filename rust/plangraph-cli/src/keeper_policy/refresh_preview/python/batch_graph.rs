//! Batch-local Keeper graph with database-backed refreshes.
mod baseline;
mod borrow;
mod connection;
mod delta;
mod edge_edit;
mod graph;
mod request;
mod sql;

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
    if store.hasattr("_native_batch_graph_installed")? {
        return Ok(());
    }
    let handler = py
        .import("plangraph.keeper.api")?
        .getattr("KeeperHandler")?;
    let timing = py.import("plangraph.keeper.timing")?;
    let postgres = py
        .import("plangraph.keeper.db_pg")?
        .getattr("PgConnection")?;
    wrap(interpreter, &store, "_apply_ops", apply)?;
    #[cfg(test)]
    {
        let proxy = connection::proxy_type(py)?;
        store.setattr("_native_batch_connection_type", proxy)?;
        wrap(interpreter, &store, "_prelock", prelock)?;
    }
    wrap(interpreter, &store, "_all_items", all_items)?;
    store.setattr("_native_batch_db_item", store.getattr("_item")?)?;
    wrap(interpreter, &store, "_item", item)?;
    wrap(interpreter, &store, "resolve_key", resolve_key)?;
    wrap(interpreter, &store, "_assert_unlocked", assert_unlocked)?;
    wrap(interpreter, &store, "_oversight_gate", oversight_gate)?;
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
    store.setattr("_native_batch_graph_installed", true)
}

/// Bind a native callable with the original method conventions and Store rule descriptor.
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
    let partial = py.import("functools")?.getattr("partialmethod")?;
    let current = class.getattr("__dict__")?.call_method1("get", (name,))?;
    let wrapper = if current.is_instance(&partial)? {
        partial.call1((native,))?
    } else {
        descriptor(interpreter, &native)?
    };
    class.setattr(name, wrapper)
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
    #[cfg(test)]
    if !store.getattr("conn")?.is(&conn) {
        store.setattr("conn", conn)?;
    }
    reply.map(Bound::unbind)
}

/// SQLite's connection methods are read-only attributes, so adapt the fixture store
/// only once its pre-lock work has finished. Postgres uses the per-thread hook.
#[cfg(test)]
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

/// Confirm a prefetched refusal against current rows before the Store audits it.
/// The transactional check still receives the Store's reconciled rows directly.
fn oversight_gate(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    if args.len() == 3 && kwargs.is_none_or(PyDictMethods::is_empty) {
        let store = args.get_item(0)?;
        if let Some(batch) = active(&store) {
            if let Some(items) = batch.early_items(&store)? {
                let principal = args.get_item(1)?;
                let ops = args.get_item(2)?;
                let py = store.py();
                return match original.call1((&store, &principal, &ops, items)) {
                    Err(error)
                        if error.value(py).is_instance(
                            &py.import("plangraph.keeper.errors")?.getattr("Refused")?,
                        )? =>
                    {
                        // The first verdict's audit details are stale too.
                        store.setattr("_oversight_fail", py.None())?;
                        let deps = store.call_method0("_build_dep_map")?;
                        let current = store.call_method1("_build_items", (deps,))?;
                        original
                            .call1((store, principal, ops, current))
                            .map(Bound::unbind)
                    }
                    result => result.map(Bound::unbind),
                };
            }
        }
    }
    original.call(args, kwargs).map(Bound::unbind)
}

/// Hand out an independent graph snapshot; a caller can edit its reply freely.
fn all_items(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let store = args.get_item(0)?;
    if let Some(adapter) = active(&store) {
        if let Some(rows) = baseline::after_items(&store, &adapter)? {
            return Ok(rows);
        }
        if let Some(rows) = adapter.items(&store)? {
            return Ok(rows);
        }
    }
    original.call(args, kwargs).map(Bound::unbind)
}

/// Read the same transaction-local row as graph checks and return a detached dict.
fn item(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    let store = args.get_item(0)?;
    if let Some(batch) = active(&store).filter(|batch| batch.in_transaction()) {
        if let Ok(key) = args.get_item(1).and_then(|key| key.extract::<String>()) {
            return batch.item(&store, &key);
        }
    }
    original.call(args, kwargs).map(Bound::unbind)
}

/// Keep alias resolution in the Store and reuse answers until the alias table changes.
fn resolve_key(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    if let Some(batch) = active(&args.get_item(0)?).filter(|batch| batch.in_transaction()) {
        if let Ok(key) = args.get_item(1).and_then(|key| key.extract::<String>()) {
            let py = args.py();
            if let Some(resolved) = batch.alias(&key) {
                return Ok(pyo3::types::PyString::new(py, &resolved)
                    .into_any()
                    .unbind());
            }
            let result = original.call(args, kwargs)?;
            batch.remember_alias(key, result.extract()?);
            return Ok(result.unbind());
        }
    }
    original.call(args, kwargs).map(Bound::unbind)
}

/// Reuse a successful history check until another event can change its verdict.
fn assert_unlocked(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    if let Some(batch) = active(&args.get_item(0)?).filter(|batch| batch.in_transaction()) {
        let row = args.get_item(1)?;
        if row.get_item("state")?.extract::<String>()? != "cancelled" {
            let key = row.get_item("key")?.extract::<String>()?;
            if batch.unlocked(&key) {
                return Ok(args.py().None());
            }
            let result = original.call(args, kwargs)?;
            batch.remember_unlocked(key);
            return Ok(result.unbind());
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
