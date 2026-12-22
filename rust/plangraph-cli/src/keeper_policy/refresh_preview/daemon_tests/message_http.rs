use pyo3::{
    prelude::*,
    types::{PyBytes, PyCFunction, PyTuple},
};

/// Dispatch an authenticated request through KeeperHandler using in-memory socket streams.
pub(super) fn request(
    server: &Bound<'_, PyAny>,
    token: &str,
    method: &str,
    path: &str,
    body: &str,
) -> PyResult<(u16, serde_json::Value)> {
    let py = server.py();
    let wire = format!(
        "{method} {path} HTTP/1.1\r\nHost: fixture\r\nAuthorization: Bearer {token}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let bytes_io = py.import("io")?.getattr("BytesIO")?;
    let input = bytes_io.call1((PyBytes::new(py, wire.as_bytes()),))?;
    let output = bytes_io.call0()?;
    let connection = namespace(py)?;
    connection.setattr("makefile", constant(py, input.unbind())?)?;
    connection.setattr("sendall", output.getattr("write")?)?;
    py.import("plangraph.keeper.api")?
        .call_method1("KeeperHandler", (&connection, ("fixture", 0), server))?;
    output.call_method1("seek", (0,))?;
    connection.setattr("makefile", constant(py, output.unbind())?)?;
    let response = py
        .import("http.client")?
        .call_method1("HTTPResponse", (&connection,))?;
    response.call_method0("begin")?;
    let status = response.getattr("status")?.extract()?;
    let body: Vec<u8> = response.call_method0("read")?.extract()?;
    let payload = serde_json::from_slice(&body)
        .map_err(|error| pyo3::exceptions::PyValueError::new_err(error.to_string()))?;
    Ok((status, payload))
}

/// Check the count and final attribution field of the poll's emitted timing record.
pub(super) fn check_timing<'a>(lines: impl IntoIterator<Item = &'a str>) {
    let records: Vec<_> = lines
        .into_iter()
        .filter(|line| line.contains("request_timing") && line.contains("verb=messages"))
        .collect();
    assert_eq!(records.len(), 1, "{records:?}");
    let record = records[0];
    assert!(record.starts_with("keeper: request_timing "), "{record}");
    assert!(record.contains(" verb=messages "), "{record}");
    assert!(record.ends_with(" principal=router"), "{record}");
}

/// Return a fixed fixture value from a callable.
pub(super) fn constant(py: Python<'_>, value: Py<PyAny>) -> PyResult<Bound<'_, PyCFunction>> {
    PyCFunction::new_closure(py, None, None, move |args: &Bound<'_, PyTuple>, _| {
        value.clone_ref(args.py())
    })
}

/// Create an instance with only the attributes required at the fixture seam.
pub(super) fn namespace(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("types")?.call_method0("SimpleNamespace")
}
