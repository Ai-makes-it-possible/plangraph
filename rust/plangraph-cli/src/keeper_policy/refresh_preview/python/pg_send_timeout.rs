//! Supply libpq's per-connection send timeout while the embedded Keeper runs.
use super::{Python, Result};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use std::sync::atomic::{AtomicBool, Ordering};

const OPTION: &str = "tcp_user_timeout";
const DEFAULT_MS: i32 = 60_000;

/// Wrap the shared connector before the daemon opens its advisory lock or writer.
pub(super) fn with_default<T>(keeper: &Python, run: impl FnOnce() -> Result<T>) -> Result<T> {
    let psycopg = keeper.module("psycopg")?;
    let original = psycopg.attr("connect")?;
    let parser = keeper
        .module("psycopg.conninfo")?
        .attr("conninfo_to_dict")?;
    let callback = pyo3::Python::attach(|py| {
        let original = original.to_bound(py).unbind();
        let parser = parser.to_bound(py).unbind();
        let reported = AtomicBool::new(false);
        PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let py = args.py();
            let explicit = explicit_timeout(parser.bind(py), args, kwargs)?;
            let options = if explicit.is_none() {
                let options = match kwargs {
                    Some(options) => options.copy()?,
                    None => PyDict::new(py),
                };
                options.set_item(OPTION, DEFAULT_MS)?;
                Some(options)
            } else {
                None
            };
            // The original PyErr reaches Keeper's connection failure handlers unchanged.
            let connection = original.bind(py).call(args, options.as_ref().or(kwargs))?;
            if !reported.swap(true, Ordering::Relaxed) {
                report_timeout(explicit.as_ref());
            }
            Ok::<_, PyErr>(connection.unbind())
        })
        .map(Bound::unbind)
    })
    .map_err(|_| "Keeper could not bind the PostgreSQL send timeout".to_owned())?;
    let callback = keeper.object(callback.into_ptr().cast(), "bind PostgreSQL send timeout")?;
    psycopg.set("connect", &callback)?;
    let result = run();
    let restored = psycopg.set("connect", &original);
    result.and_then(|status| restored.map(|()| status))
}

/// Recognize libpq's URI and keyword forms without changing the supplied connection string.
fn explicit_timeout<'py>(
    parser: &Bound<'py, PyAny>,
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    if let Some(options) = kwargs {
        if let Some(value) = options.get_item(OPTION)?.filter(|value| !value.is_none()) {
            return Ok(Some(value));
        }
    }
    let conninfo = if args.is_empty() {
        kwargs
            .map(|options| options.get_item("conninfo"))
            .transpose()?
            .flatten()
    } else {
        Some(args.get_item(0)?)
    };
    let parsed = match conninfo {
        Some(conninfo) => parser.call1((conninfo,))?,
        None => parser.call0()?,
    };
    parsed.cast::<PyDict>()?.get_item(OPTION)
}

/// Log the first connection's setting using only numeric or fixed text.
fn report_timeout(explicit: Option<&Bound<'_, PyAny>>) {
    let millis = match explicit {
        Some(value) => value
            .str()
            .ok()
            .and_then(|text| text.to_str().ok()?.trim().parse::<i32>().ok()),
        None => Some(DEFAULT_MS),
    };
    if let Some(millis) = millis {
        eprintln!("keeper: postgres tcp_user_timeout_ms={millis}");
    } else {
        eprintln!("keeper: postgres tcp_user_timeout has an explicit override");
    }
}
