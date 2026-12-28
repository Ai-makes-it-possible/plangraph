//! Observe one request through authorization, cache admission and the actual HTTP send.
use super::{cache::Required, forward, wrap, Object, Python, Raw, Result, HTTP_WAIT};
use crate::keeper_policy::refresh_preview::python::batch::{invoke, method};
use std::{
    cell::RefCell,
    ptr,
    time::{Duration, Instant},
};

struct Request {
    handler: Raw,
    snapshot: bool,
    costs: Costs,
    view: &'static str,
    outcome: &'static str,
    gzip: bool,
    encoding: &'static str,
    retry: bool,
    required: Option<Required>,
}

thread_local! {
    static REQUEST: RefCell<Option<Request>> = const { RefCell::new(None) };
}

pub(super) struct Costs {
    start: Instant,
    pub(super) reader_start: Instant,
    pub cache: &'static str,
    pub build: Duration,
    pub encode: Duration,
    pub hold: Duration,
    pub bytes: usize,
}

impl Costs {
    /// Initialize an attempt with no work attributed yet.
    pub(super) fn new() -> Self {
        Self {
            start: Instant::now(),
            reader_start: Instant::now(),
            cache: "none",
            build: Duration::ZERO,
            encode: Duration::ZERO,
            hold: Duration::ZERO,
            bytes: 0,
        }
    }

    /// Emit one terminal record for a configured file attempt.
    pub(super) fn emit_file(&self, ok: bool) {
        let outcome = if ok && self.bytes == 0 {
            "skipped"
        } else if ok {
            "ok"
        } else {
            "error"
        };
        self.emit("snapshot_file_timing", "file", outcome, "");
    }

    /// Emit only fixed labels and numeric measurements.
    fn emit(&self, event: &str, view: &str, outcome: &str, encoding: &str) {
        eprintln!(
            "keeper: {event} outcome={outcome} view={view} cache={} serve_ms={} hold_ms={} build_ms={} encode_ms={} bytes={}{encoding}",
            self.cache, self.start.elapsed().as_millis(), self.hold.as_millis(),
            self.build.as_millis(), self.encode.as_millis(), self.bytes
        );
    }
}

/// Accumulate cache work separately from the dispatch and send timing.
pub(super) fn record(costs: Costs) {
    update(|request| {
        request.costs.cache = costs.cache;
        request.costs.build += costs.build;
        request.costs.encode += costs.encode;
    });
}

/// Mark an admitted request that must restart authorization before responding.
pub(super) fn retry() {
    update(|request| request.retry = true);
}

/// The first head this request saw, kept over its authorization retries.
pub(super) fn required() -> Option<Required> {
    REQUEST.with_borrow(|request| {
        request
            .as_ref()
            .and_then(|request| request.required.clone())
    })
}

pub(super) fn require(head: Option<Required>) {
    update(|request| request.required = head);
}

/// Record the effective validated response view.
pub(super) fn view(label: &'static str) {
    update(|request| request.view = label);
}

/// Mark the encoding of the native success payload before it crosses the dispatch seam.
pub(super) fn representation(gzip: bool) {
    update(|request| request.gzip = gzip);
}

/// Return the original request start for committed head observations.
pub(super) fn start() -> Option<Instant> {
    REQUEST.with_borrow(|request| request.as_ref().map(|request| request.costs.start))
}

/// Apply the wait budget across authorization retries.
pub(super) fn deadline() -> Option<Instant> {
    REQUEST.with_borrow(|request| {
        request
            .as_ref()
            .map(|request| request.costs.start + HTTP_WAIT)
    })
}

/// Borrow the current handler only on the Python thread dispatching this snapshot.
pub(super) fn handler(py: &Python) -> Option<Object<'_>> {
    REQUEST.with_borrow(|request| {
        request.as_ref().map(|request| {
            unsafe { (py.0.incref)(request.handler) };
            Object {
                python: py,
                value: request.handler,
            }
        })
    })
}

pub(super) fn snapshot_handler(py: &Python) -> Option<Object<'_>> {
    if REQUEST.with_borrow(|request| request.as_ref().is_some_and(|request| request.snapshot)) {
        handler(py)
    } else {
        None
    }
}

/// Update the current request without holding a borrow across a Python call.
fn update(work: impl FnOnce(&mut Request)) {
    REQUEST.with_borrow_mut(|request| {
        if let Some(request) = request {
            work(request);
        }
    });
}

/// Preserve existing request and response paths, forwarding pre-encoded entities at the send seam.
pub(super) fn install(py: &Python, handler: &Object<'_>) -> Result<()> {
    wrap(py, handler, "_request", &method_ref::REQUEST)?;
    wrap(py, handler, "_send", &method_ref::SEND)?;
    wrap(py, handler, "_json", &method_ref::JSON)?;
    let timing = py.module("plangraph.keeper.timing")?;
    wrap(
        py,
        &timing.attr("KeeperLock")?,
        "release",
        &method_ref::RELEASE,
    )
}

mod method_ref {
    use super::*;
    pub(super) static REQUEST: super::super::MethodDef =
        method(c"native_snapshot_request", request);
    pub(super) static SEND: super::super::MethodDef = method(c"native_snapshot_send", send);
    pub(super) static JSON: super::super::MethodDef = method(c"native_snapshot_json", json);
    pub(super) static RELEASE: super::super::MethodDef =
        method(c"native_snapshot_release", release);
}

/// Measure one configured GET through the original dispatcher and any reauthorization.
unsafe extern "C" fn request(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let handler = args.tuple_at(0)?;
        let method = py.decode(&args.tuple_at(1)?)?;
        if method != "GET" || !handler.attr("server")?.attr_or_none("read_path")?.truth()? {
            return Ok(forward(&original, &args, ptr::null_mut()));
        }
        let split = py.module("urllib.parse")?.attr("urlsplit")?;
        let Some(split) = split.call_preserving_error(&[&handler.attr("path")?], || Ok(()))? else {
            py.clear_exception();
            return Ok(forward(&original, &args, ptr::null_mut()));
        };
        let path = py.decode(&split.attr("path")?)?;
        let verb = path
            .strip_prefix("/v1/")
            .and_then(|p| p.split('/').find(|p| !p.is_empty()));
        if !matches!(verb, Some("snapshot" | "ready" | "show")) {
            return Ok(forward(&original, &args, ptr::null_mut()));
        }
        REQUEST.set(Some(Request {
            handler: handler.value,
            snapshot: verb == Some("snapshot"),
            costs: Costs::new(),
            view: "full",
            outcome: "error",
            gzip: false,
            encoding: " encoding=identity",
            retry: false,
            required: None,
        }));
        let result = dispatch(py, &handler, &original, &args);
        if let Some(request) = REQUEST.take().filter(|request| request.snapshot) {
            request.costs.emit(
                "snapshot_serve_timing",
                request.view,
                request.outcome,
                request.encoding,
            );
        }
        result
    })
}

/// Clear any closed read context and send deferred responses after the writer lock exits.
fn dispatch<'py>(
    py: &'py Python,
    handler: &Object<'py>,
    original: &Object<'py>,
    args: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let none = py.module("builtins")?.attr("None")?;
    loop {
        let result = original
            .forward_preserving_error(args, || handler.set("_native_snapshot_reader", &none))?;
        if result.is_none() {
            return Ok(None);
        }
        if !REQUEST.with_borrow(|request| request.as_ref().is_some_and(|request| request.retry)) {
            let pending = handler.attr_or_none("_native_snapshot_send")?;
            if pending.truth()? {
                handler.set("_native_snapshot_send", &none)?;
                let bound = handler.attr("_send")?;
                return Ok(forward(&bound, &pending, ptr::null_mut()));
            }
            return Ok(result);
        }
        update(|request| request.retry = false);
        if deadline().is_some_and(|end| Instant::now() >= end) {
            return handler.method("_json", &[&py.int(503)?, &py.json(
                &serde_json::json!({"error":"unavailable","msg":"snapshot generation unavailable"})
            )?]).map(Some);
        }
    }
}

/// Forward canonical bytes using the effective view's MIME type.
unsafe extern "C" fn json(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(handler) = handler(py) else {
            return Ok(forward(&original, &args, ptr::null_mut()));
        };
        let body = args.tuple_at(2)?;
        let builtins = py.module("builtins")?;
        if builtins.method("type", &[&body])?.value != builtins.attr("bytes")?.value {
            return Ok(forward(&original, &args, ptr::null_mut()));
        }
        let (text, gzip) = REQUEST.with_borrow(|request| {
            let request = request.as_ref().unwrap();
            (request.view == "text", request.gzip)
        });
        let mime = if text {
            "text/plain; charset=utf-8"
        } else {
            "application/json; charset=utf-8"
        };
        let headers = if gzip {
            &[("Vary", "Accept-Encoding"), ("Content-Encoding", "gzip")][..]
        } else {
            &[("Vary", "Accept-Encoding")][..]
        };
        handler.attr("_send")?.call_preserving_error(
            &[
                &args.tuple_at(1)?,
                &body,
                &py.text(mime)?,
                &py.json(&headers)?,
            ],
            || Ok(()),
        )
    })
}

/// Defer a locked send, then account the actual response entity on the unlocked invocation.
unsafe extern "C" fn send(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(handler) = handler(py) else {
            return Ok(forward(&original, &args, ptr::null_mut()));
        };
        let none = py.module("builtins")?.attr("None")?;
        if REQUEST.with_borrow(|request| request.as_ref().is_some_and(|request| request.retry)) {
            return Ok(Some(none));
        }
        if snapshot_handler(py).is_none() {
            return Ok(forward(&original, &args, ptr::null_mut()));
        }
        if handler
            .attr("server")?
            .attr("lock")?
            .method("_is_owned", &[])?
            .truth()?
        {
            handler.set(
                "_native_snapshot_send",
                &args.method(
                    "__getitem__",
                    &[&py
                        .module("builtins")?
                        .method("slice", &[&py.int(1)?, &none])?],
                )?,
            )?;
            return Ok(Some(none));
        }
        let status = args.tuple_at(1)?.decode_json::<u16>()?;
        let bytes = args
            .tuple_at(2)?
            .method("__len__", &[])?
            .decode_json::<usize>()?;
        let result = original.forward_preserving_error(&args, || {
            let started = handler.attr_or_none("_sent")?.truth()?;
            if started {
                update(|request| {
                    request.costs.bytes = bytes;
                    request.encoding = if status == 200 && request.gzip {
                        " encoding=gzip"
                    } else {
                        " encoding=identity"
                    };
                });
            }
            Ok(())
        })?;
        if result.is_some() {
            update(|request| {
                request.outcome = match status {
                    200..=299 => "ok",
                    400 => "invalid",
                    401 | 403 => "denied",
                    503 => "unavailable",
                    _ => "error",
                };
            });
        }
        Ok(result)
    })
}

/// Record actual outer ownership at the established lock release seam.
unsafe extern "C" fn release(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if let Some(handler) = handler(py) {
            let _ = (|| -> Result<()> {
                let lock = args.tuple_at(0)?;
                if handler.attr("server")?.attr("lock")?.value == lock.value
                    && lock.method("depth", &[])?.decode_json::<u64>()? == 1
                {
                    let start = lock.attr("_start")?.decode_json::<u64>()?;
                    let end = py
                        .module("plangraph.keeper.timing")?
                        .method("ns_clock", &[])?
                        .decode_json::<u64>()?;
                    update(|request| {
                        request.costs.hold += Duration::from_nanos(end.saturating_sub(start))
                    });
                }
                Ok(())
            })();
        }
        Ok(forward(&original, &args, ptr::null_mut()))
    })
}

/// Retain the existing writer and request timing parts while the native path owns their work.
pub(super) fn measured<'py>(function: &Object<'py>, part: &str) -> Result<Object<'py>> {
    let py = function.python;
    py.module("plangraph.keeper.timing")?
        .attr("measured")?
        .call(&[], &[("part", &py.text(part)?)])?
        .call(&[function], &[])
}
