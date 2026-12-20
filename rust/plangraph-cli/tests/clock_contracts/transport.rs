use crate::{json, namespace, python, Clock, Patch};
use pyo3::{exceptions::PyTimeoutError, prelude::*, types::*};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};

/// The fleet health probe supplies its dedicated budget and caches the refusal.
#[test]
fn prober_answers_unreachable_peers_within_budget() {
    python(|py| {
        let client = py.import("plangraph.fleet_bus.client")?;
        let clock = Clock::default();
        let elapsed = clock.clone();
        let error = client.getattr("TransportError")?.unbind();
        let transport =
            PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<Py<PyAny>> {
                let py = args.py();
                let timeout: f64 = args.get_item(0)?.getattr("timeout")?.extract()?;
                let elapsed = elapsed.clone();
                let error = error.clone_ref(py);
                let request = PyCFunction::new_closure(
                    py,
                    None,
                    None,
                    move |args, kwargs| -> PyResult<()> {
                        assert!(!kwargs.unwrap().get_item("auth")?.unwrap().is_truthy()?);
                        elapsed.advance((timeout * 1000.0).round() as u64);
                        Err(PyErr::from_value(
                            error.bind(args.py()).call1(("fixture timeout",))?,
                        ))
                    },
                )?;
                Ok(namespace(py, &[("request", request.as_any())])?.unbind())
            })?;
        let _http = Patch::set(client.as_any(), "HttpTransport", transport.as_any())?;
        let cfg = client
            .getattr("Config")?
            .call1(("fixture", "runner", "key-id", "fixture", "fixture"))?;
        let endpoint = "http://192.0.2.1:8765";
        let peers = PyDict::new(py);
        peers.set_item(endpoint, PyDict::new(py))?;
        let probe = client.getattr("_Prober")?.call1((cfg, peers))?;
        assert!(!probe.call1((endpoint,))?.is_truthy()?);
        assert_eq!(clock.millis(), 2000);
        assert!(!probe.call1((endpoint,))?.is_truthy()?);
        assert_eq!(clock.millis(), 2000);
        Ok(())
    });
}

/// The anchor client times out the silent read and closes its socket.
#[cfg(unix)]
#[test]
fn silent_service_times_out_quickly() {
    python(|py| {
        let anchor = py.import("plangraph.keeper.anchor")?;
        let socket = anchor.getattr("socket")?;
        let clock = Clock::default();
        let elapsed = clock.clone();
        let timeout = Arc::new(AtomicU64::new(0));
        let limit = timeout.clone();
        let set_timeout =
            PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<()> {
                let wait: f64 = args.get_item(0)?.extract()?;
                limit.store((wait * 1000.0).round() as u64, Ordering::Relaxed);
                Ok(())
            })?;
        let recv = PyCFunction::new_closure(py, None, None, move |_, _| -> PyResult<()> {
            elapsed.advance(timeout.load(Ordering::Relaxed));
            Err(PyTimeoutError::new_err("fixture"))
        })?;
        let closed = Arc::new(AtomicBool::new(false));
        let observed = closed.clone();
        let close = PyCFunction::new_closure(py, None, None, move |_, _| {
            observed.store(true, Ordering::Relaxed)
        })?;
        let noop = PyCFunction::new_closure(py, None, None, |_, _| ())?;
        let instance = namespace(
            py,
            &[
                ("settimeout", set_timeout.as_any()),
                ("recv", recv.as_any()),
                ("close", close.as_any()),
                ("connect", noop.as_any()),
                ("sendall", noop.as_any()),
                ("shutdown", noop.as_any()),
            ],
        )?
        .unbind();
        let factory =
            PyCFunction::new_closure(py, None, None, move |args, _| instance.clone_ref(args.py()))?;
        let replacement = namespace(
            py,
            &[
                ("socket", factory.as_any()),
                ("AF_UNIX", &socket.getattr("AF_UNIX")?),
                ("SOCK_STREAM", &socket.getattr("SOCK_STREAM")?),
                ("SHUT_WR", &socket.getattr("SHUT_WR")?),
            ],
        )?;
        let _socket = Patch::set(anchor.as_any(), "socket", &replacement)?;
        let config = json(py, r#"{"anchor_socket":"fixture.sock"}"#)?;
        let error = anchor
            .call_method1("submit", (config, PyDict::new(py)))
            .unwrap_err();
        assert!(error.matches(py, anchor.getattr("AnchorError")?).unwrap());
        assert_eq!(clock.millis(), 1000);
        assert!(closed.load(Ordering::Relaxed));
        Ok(())
    });
}

/// Successful chunks cannot reset a graph request's total read deadline.
#[test]
fn slow_drip_response_hits_total_budget() {
    python(|py| {
        let module = py.import("plangraph.kg_export")?;
        let clock = Clock::default();
        let _time = clock.install(&module)?;
        let elapsed = clock.clone();
        let reads = Arc::new(AtomicU64::new(0));
        let count = reads.clone();
        let read = PyCFunction::new_closure(py, None, None, move |args, _| {
            elapsed.advance(250);
            let n = count.fetch_add(1, Ordering::Relaxed);
            PyBytes::new(args.py(), if n < 8 { b" " } else { b"" }).unbind()
        })?;
        let response = namespace(py, &[("read", read.as_any())])?.unbind();
        let enter =
            PyCFunction::new_closure(py, None, None, move |args, _| response.clone_ref(args.py()))?;
        let exit = PyCFunction::new_closure(py, None, None, |_, _| false)?;
        let methods = PyDict::new(py);
        methods.set_item("__enter__", enter)?;
        methods.set_item("__exit__", exit)?;
        let context = py
            .get_type::<PyType>()
            .call1(("ResponseContext", PyTuple::empty(py), methods))?
            .call0()?
            .unbind();
        let open =
            PyCFunction::new_closure(py, None, None, move |args, _| context.clone_ref(args.py()))?;
        let _opener = Patch::set(
            module.as_any(),
            "_OPENER",
            &namespace(py, &[("open", open.as_any())])?,
        )?;
        let transport =
            module
                .getattr("OmnigraphClient")?
                .call1(("http://127.0.0.1:1", "fixture", 0.3))?;
        let error = transport.call1(("g", "fixture", "q")).unwrap_err();
        assert!(error.matches(py, module.getattr("KgError")?).unwrap());
        assert!(error.to_string().contains("read too slow"));
        assert_eq!(reads.load(Ordering::Relaxed), 4);
        assert_eq!(clock.millis(), 1000);
        Ok(())
    });
}
