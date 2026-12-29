//! Read committed data outside the HTTP lock and publish batch counts on its timing line.
use super::{Graph, EARLY};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyList, PyTuple},
};

/// Start the normal request with an optional committed graph from its read connection.
pub(super) fn write(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    if args.len() < 4 || args.get_item(1)?.extract::<String>()? != "apply_ops" {
        return original.call(args, kwargs).map(Bound::unbind);
    }
    let body = args.get_item(2)?;
    let principal = args.get_item(3)?;
    let role = principal.getattr("role")?.extract::<String>()?;
    let ops = body
        .cast::<PyDict>()
        .ok()
        .and_then(|body| body.get_item("ops").ok().flatten());
    let count = ops
        .as_ref()
        .and_then(|ops| ops.cast::<PyList>().ok())
        .map_or(0, PyListMethods::len);
    note(args.py(), "_batch_changes", count);
    note(args.py(), "_batch_reads", 0);
    note(args.py(), "_batch_final_ms", 0);
    if count == 0 || !matches!(role.as_str(), "router" | "l1" | "oversight") {
        return original.call(args, kwargs).map(Bound::unbind);
    }
    let handler = args.get_item(0)?;
    if unsupported_key(&handler)? {
        return original.call(args, kwargs).map(Bound::unbind);
    }
    let server = handler.getattr("server")?;
    let early = if server
        .getattr("read_schema")
        .is_ok_and(|value| !value.is_none())
    {
        prefetch(&server).unwrap_or(None)
    } else {
        None
    };
    EARLY.replace(Some(early));
    let result = original.call(args, kwargs);
    EARLY.take();
    result.map(Bound::unbind)
}

/// Leave unsupported retry headers to the dispatcher before opening a reader.
fn unsupported_key(handler: &Bound<'_, PyAny>) -> PyResult<bool> {
    if !handler.hasattr("headers")?
        || handler
            .getattr("headers")?
            .call_method1("get", ("Idempotency-Key",))?
            .is_none()
    {
        return Ok(false);
    }
    Ok(!handler
        .py()
        .import("plangraph.keeper.api_routes")?
        .getattr("RETRYABLE_WRITES")?
        .contains("apply_ops")?)
}

/// Use only the independent committed-read store while the writer lock is released.
fn prefetch(server: &Bound<'_, PyAny>) -> PyResult<Option<Graph>> {
    let py = server.py();
    let outside = py
        .import("plangraph.keeper.timing")?
        .call_method1("outside_request_lock", (server.getattr("lock")?,))?;
    in_context(&outside, |_| {
        let view = server.call_method0("read_store")?;
        in_context(&view, Graph::committed)
    })
}

/// Leave both context managers on failures, preserving Python's exception type.
pub(super) fn in_context<'py, T>(
    manager: &Bound<'py, PyAny>,
    work: impl FnOnce(&Bound<'py, PyAny>) -> PyResult<T>,
) -> PyResult<T> {
    let view = manager.call_method0("__enter__")?;
    let result = work(&view);
    let py = manager.py();
    if let Err(error) = &result {
        manager.call_method1(
            "__exit__",
            (error.get_type(py), error.value(py), error.traceback(py)),
        )?;
    } else {
        manager.call_method1("__exit__", (py.None(), py.None(), py.None()))?;
    }
    result
}

/// Count each full item-table query in the timed request, also when a graph is discarded.
pub(super) fn read(
    original: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Py<PyAny>> {
    count_read(args.py());
    original.call(args, kwargs).map(Bound::unbind)
}

/// Record a complete item read from either the store or the native prefetch.
pub(super) fn count_read(py: Python<'_>) {
    let _ = (|| -> PyResult<()> {
        let parts = parts(py)?;
        let count = parts.getattr("_batch_reads")?.extract::<usize>()?;
        parts.setattr("_batch_reads", count + 1)
    })();
}

/// Timing is advisory and cannot make a write fail.
pub(super) fn note(py: Python<'_>, name: &str, count: usize) {
    let _ = parts(py).and_then(|parts| parts.setattr(name, count));
}

/// Access the trace already owned by the Python request timer.
fn parts(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("plangraph.keeper.timing")?
        .getattr("_parts")?
        .call_method0("get")
}

/// Record apply_ops even below the threshold and extend only its request timing line.
pub(super) fn install_timing(timing: &Bound<'_, PyAny>) -> PyResult<()> {
    let latency = timing
        .getattr("_LATENCY_VERBS")?
        .call_method1("union", (["apply_ops"],))?;
    timing.setattr("_LATENCY_VERBS", latency)?;
    let original = timing.getattr("_emit")?.unbind();
    let emit = PyCFunction::new_closure(timing.py(), None, None, move |args, kwargs| {
        let py = args.py();
        let parts = args.get_item(4)?;
        let outcome = original.bind(py).call(args, kwargs)?;
        if args.get_item(0)?.extract::<String>()? == "request_timing" {
            let _ = append_counts(&parts);
        }
        Ok::<_, PyErr>(outcome.unbind())
    })?;
    timing.setattr("_emit", emit)
}

/// The original emitter buffers the line until after the lock has been released.
fn append_counts(parts: &Bound<'_, PyAny>) -> PyResult<()> {
    let changes = parts.getattr("_batch_changes")?.extract::<usize>()?;
    let reads = parts
        .getattr("_batch_reads")
        .and_then(|reads| reads.extract::<usize>())
        .unwrap_or(0);
    let final_ms = parts
        .getattr("_batch_final_ms")
        .and_then(|value| value.extract::<usize>())
        .unwrap_or(0);
    let pending = parts.getattr("pending")?.cast_into::<PyList>()?;
    if let Some(index) = pending.len().checked_sub(1) {
        let line = pending.get_item(index)?.extract::<String>()?;
        if line.starts_with("keeper: request_timing ") && line.contains(" verb=apply_ops ") {
            pending.set_item(
                index,
                format!(
                    "{line} changes={changes} whole_item_reads={reads} final_check_ms={final_ms}"
                ),
            )?;
        }
    }
    Ok(())
}
