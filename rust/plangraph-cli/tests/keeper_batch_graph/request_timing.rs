//! Measure the production dispatcher through the final release of its Keeper lock.
use pyo3::{
    prelude::*,
    types::{PyBytes, PyCFunction, PyDict},
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicU64, Ordering::Relaxed},
    Arc, Mutex,
};

const NS_PER_MS: u64 = 1_000_000;

pub(super) struct RequestTiming {
    pub(super) lock_hold_ns: u64,
    pub(super) initial_hold_ns: u64,
    pub(super) reacquired_hold_ns: u64,
    pub(super) before_lock_ns: u64,
    pub(super) snapshot_ns: u64,
    pub(super) response_ns: u64,
}

/// Construct the same lock as the real HTTP server.
pub(super) fn lock(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("plangraph.keeper.timing")?
        .call_method0("KeeperLock")
}

/// Capture the encoded HTTP response in memory and measure every dispatch hold.
pub(super) fn measure(
    handler: &Bound<'_, PyAny>,
    lock: &Bound<'_, PyAny>,
    body: &Value,
    token: &str,
) -> PyResult<(Value, RequestTiming)> {
    let py = handler.py();
    let headers = handler.getattr("headers")?;
    let body = body.to_string();
    headers.set_item("Authorization", format!("Bearer {token}"))?;
    headers.set_item("Content-Length", body.len())?;
    let io = py.import("io")?;
    let output = io.call_method0("BytesIO")?;
    handler.setattr("path", "/v1/apply_ops")?;
    handler.setattr("requestline", "POST /v1/apply_ops HTTP/1.1")?;
    handler.setattr("request_version", "HTTP/1.1")?;
    handler.setattr("wfile", &output)?;
    handler.setattr(
        "rfile",
        io.call_method1("BytesIO", (PyBytes::new(py, body.as_bytes()),))?,
    )?;
    let server = handler.getattr("server")?;
    let writer = py
        .import("plangraph.keeper.snapshot_writer")?
        .call_method1("SnapshotWriter", (py.None(), 1.0, 2.0))?;
    server.setattr("snapshot_writer", &writer)?;

    let snapshot_ns = time_phase(handler, lock, "_snapshot")?;
    let response_ns = time_phase(handler, lock, "_json")?;
    let result = handler.call_method1("_handle", ("POST",));
    handler.delattr("_snapshot")?;
    handler.delattr("_json")?;
    result?;
    let wire = output.call_method0("getvalue")?;
    let wire = String::from_utf8_lossy(wire.cast::<PyBytes>()?.as_bytes());
    let (headers, body) = wire.split_once("\r\n\r\n").expect("HTTP response");
    assert!(headers.starts_with("HTTP/1.1 200 "), "{wire}");
    assert_eq!(writer.getattr("_gen")?.extract::<u64>()?, 1);
    let reply = serde_json::from_str(body).expect("encoded HTTP JSON reply");

    let mut holds = Vec::new();
    for span in lock.getattr("_spans")?.try_iter()? {
        let (start, end, holder) = span?.extract::<(u64, u64, String)>()?;
        if holder == "apply_ops" {
            holds.push((start, end));
        }
    }
    let (&(initial_start, initial_end), later_holds) =
        holds.split_first().expect("expected the dispatch hold");
    let initial_hold_ns = initial_end - initial_start;
    let reacquired_hold_ns = later_holds.iter().map(|(start, end)| end - start).sum();
    let before_lock_ns = later_holds
        .first()
        .map_or(0, |(start, _)| start - initial_end);
    let snapshot_ns = snapshot_ns.lock().unwrap().expect("locked snapshot phase");
    let response_ns = response_ns.lock().unwrap().expect("locked response phase");
    Ok((
        reply,
        RequestTiming {
            lock_hold_ns: initial_hold_ns + reacquired_hold_ns,
            initial_hold_ns,
            reacquired_hold_ns,
            before_lock_ns,
            snapshot_ns,
            response_ns,
        },
    ))
}

/// Attribute the post-write work and require it to run while the lock is held.
fn time_phase(
    handler: &Bound<'_, PyAny>,
    lock: &Bound<'_, PyAny>,
    name: &str,
) -> PyResult<Arc<Mutex<Option<u64>>>> {
    let py = handler.py();
    let name = name.to_owned();
    let original = handler.getattr(&name)?.unbind();
    let lock = lock.clone().unbind();
    let phase = Arc::new(Mutex::new(None));
    let elapsed = Arc::clone(&phase);
    let clock = py
        .import("plangraph.keeper.timing")?
        .getattr("ns_clock")?
        .unbind();
    let call = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let py = args.py();
        let clock = clock.bind(py);
        let owned = lock.bind(py).call_method0("_is_owned")?.is_truthy()?;
        let start = clock.call0()?.extract::<u64>()?;
        let result = original.bind(py).call(args, kwargs)?;
        let end = clock.call0()?.extract::<u64>()?;
        if owned && lock.bind(py).call_method0("_is_owned")?.is_truthy()? {
            *elapsed.lock().unwrap() = Some(end - start);
        }
        Ok::<_, PyErr>(result.unbind())
    })?;
    handler.setattr(&name, call)?;
    Ok(phase)
}

/// Preserve sub-millisecond distinctions in the benchmark reports.
pub(super) fn milliseconds(ns: u64) -> f64 {
    ns as f64 / NS_PER_MS as f64
}

/// Compare the lock budget at the lock clock's resolution.
pub(super) fn within_limit(ns: u64, limit_ms: u64) -> bool {
    ns <= limit_ms * NS_PER_MS
}

/// Drive the real dispatcher with a synthetic write and a deterministic lock clock.
pub(crate) fn counts_snapshot_and_response_in_the_dispatch_hold() {
    super::with_python(|py| {
        for hold_count in [2, 3, 1] {
            verify_dispatch_hold(py, hold_count).unwrap();
        }
    });
}

/// Check the complete dispatcher hold with zero, one, or two unlocked phases.
fn verify_dispatch_hold(py: Python<'_>, hold_count: u64) -> PyResult<()> {
    let timing = py.import("plangraph.keeper.timing")?;
    let ticks = Arc::new(AtomicU64::new(0));
    let clock_ticks = Arc::clone(&ticks);
    let clock = PyCFunction::new_closure(py, None, None, move |_, _| {
        Ok::<_, PyErr>(clock_ticks.fetch_add(NS_PER_MS, Relaxed))
    })?;
    let auth = py.import("plangraph.keeper.auth")?;
    let principal = auth
        .call_method1(
            "Principal",
            ("fixture", "router", Vec::<String>::new(), py.None()),
        )?
        .unbind();
    let authenticate = PyCFunction::new_closure(py, None, None, move |args, _| {
        Ok::<_, PyErr>(principal.clone_ref(args.py()))
    })?;
    let patch = py.import("unittest.mock")?.getattr("patch")?;
    let fake_clock = patch.call_method1("object", (&timing, "ns_clock", clock))?;
    let fake_auth = patch.call_method1("object", (&auth, "authenticate", authenticate))?;
    let lock = lock(py)?;
    let none = py.None();
    let store = py.import("types")?.call_method0("SimpleNamespace")?;
    store.setattr("conn", &none)?;
    let handler = super::http::make_handler(&store, &lock, none.bind(py), none.bind(py))?;
    let writer_lock = lock.clone().unbind();
    let write = PyCFunction::new_closure(py, None, None, move |args, _| {
        let py = args.py();
        for hold in 1..=hold_count {
            ticks.fetch_add(hold * 10 * NS_PER_MS, Relaxed);
            if hold < hold_count {
                let gap = py
                    .import("plangraph.keeper.timing")?
                    .call_method1("outside_request_lock", (writer_lock.bind(py),))?;
                super::in_context(&gap, || {
                    ticks.fetch_add(100 * NS_PER_MS, Relaxed);
                    Ok(())
                })?;
            }
        }
        let reply = PyDict::new(py);
        reply.set_item("applied", 1)?;
        Ok::<_, PyErr>(reply.unbind())
    })?;
    handler.setattr("_write", write)?;
    super::in_context(&fake_clock, || {
        super::in_context(&fake_auth, || {
            let (reply, timing) = measure(&handler, &lock, &json!({"ops":[]}), "fixture")?;
            assert_eq!(reply, json!({"applied":1}));
            if hold_count > 1 {
                assert!(timing.before_lock_ns >= 100 * NS_PER_MS);
                assert!(timing.lock_hold_ns < timing.before_lock_ns);
                assert!(timing.reacquired_hold_ns > timing.snapshot_ns + timing.response_ns);
            } else {
                assert_eq!(timing.before_lock_ns, 0);
            }
            // One release tick per hold and four clock reads around snapshot and JSON.
            let expected_ms = (1..=hold_count).map(|hold| hold * 10 + 1).sum::<u64>() + 4;
            assert_eq!(
                timing.lock_hold_ns,
                expected_ms * NS_PER_MS,
                "{hold_count} holds"
            );
            assert_eq!(timing.snapshot_ns, NS_PER_MS);
            assert_eq!(timing.response_ns, NS_PER_MS);
            Ok(())
        })
    })
}
