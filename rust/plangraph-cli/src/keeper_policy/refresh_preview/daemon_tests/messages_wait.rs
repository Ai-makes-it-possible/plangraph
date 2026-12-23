mod messages_wait {
    use pyo3::{
        prelude::*,
        types::{PyCFunction, PyDict, PyTuple},
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    };

    const WAIT_SECONDS: f64 = 2.0;

    /// Use the authenticated HTTP route in both modes, including its real request timer.
    pub(super) fn exercise(wait: bool) {
        Python::attach(|py| {
            for committed in [false, true] {
                run(py, committed, wait).unwrap_or_else(|error| {
                    error.print(py);
                    panic!("message poll failed (committed={committed}, wait={wait})");
                });
            }
        });
    }

    /// Install fixture-local store, wait and timing seams around an actual HTTP request.
    fn run(py: Python<'_>, committed: bool, wait: bool) -> PyResult<()> {
        let timing = py.import("plangraph.keeper.timing")?;
        let poll = py.import("plangraph.keeper.messages_poll")?;
        let fixture = Fixture::new(py, committed, wait)?;
        let itertools = py.import("itertools")?;
        let clock = itertools.call_method1("count", (1.0, 0.001))?;
        let output = py.import("builtins")?.call_method0("list")?;
        let stack = py.import("contextlib")?.call_method0("ExitStack")?;
        let patch = py.import("unittest.mock")?.getattr("patch")?;
        let seams = [
            (timing.as_any(), "clock", clock.getattr("__next__")?),
            (timing.as_any(), "_output", output.getattr("append")?),
            (poll.as_any(), "time", fixture.poll_time.clone()),
        ];
        let result = (|| {
            for (module, attr, replacement) in seams {
                let scope = patch.call_method1("object", (module, attr, replacement))?;
                stack.call_method1("enter_context", (scope,))?;
            }
            fixture.request(wait)
        })();
        stack.call_method0("close")?;
        let (status, payload) = result?;
        assert_eq!(status, 200, "{payload}");
        assert_eq!(payload, serde_json::json!({"rows": [{"seq": 1}]}));
        if wait {
            let states = fixture.states.lock().unwrap();
            let expected = if committed {
                [(Some(0), false), (Some(1), true)]
            } else {
                [(None, false), (None, true)]
            };
            assert_eq!(&*states, &expected);
            assert_eq!(fixture.views.load(Relaxed), if committed { 2 } else { 0 });
        } else {
            let lines: Vec<String> = output.extract()?;
            let records: Vec<_> = lines
                .iter()
                .filter(|line| {
                    line.starts_with("keeper: request_timing ") && line.contains(" verb=messages ")
                })
                .collect();
            assert_eq!(records.len(), 1, "{lines:?}");
            assert!(records[0].ends_with(" principal=router"), "{records:?}");
        }
        Ok(())
    }

    type ReadStates = Arc<std::sync::Mutex<Vec<(Option<usize>, bool)>>>;

    struct Fixture<'py> {
        server: Bound<'py, PyAny>,
        poll_time: Bound<'py, PyAny>,
        writer: Bound<'py, PyAny>,
        paused: Bound<'py, PyAny>,
        states: ReadStates,
        views: Arc<AtomicUsize>,
    }

    impl<'py> Fixture<'py> {
        /// Create distinct committed read views over the row published by the competing writer.
        fn new(py: Python<'py>, committed: bool, wait: bool) -> PyResult<Self> {
            let threading = py.import("threading")?;
            let paused = threading.call_method0("Event")?;
            let published = threading.call_method0("Event")?;
            if !wait {
                published.call_method0("set")?;
            }
            let lock = py
                .import("plangraph.keeper.timing")?
                .call_method0("KeeperLock")?;
            let server = namespace(py)?;
            server.setattr("lock", &lock)?;
            server.setattr("read_path", if committed { Some("fixture") } else { None })?;
            server.setattr("read_schema", py.None())?;
            let store = namespace(py)?;
            let conn = namespace(py)?;
            let row = PyDict::new(py);
            for (name, value) in [("name", "router"), ("role", "router"), ("projects", "[]")] {
                row.set_item(name, value)?;
            }
            row.set_item("family", py.None())?;
            let cursor = namespace(py)?;
            cursor.setattr("fetchone", constant(py, row.into_any().unbind())?)?;
            conn.setattr("execute", constant(py, cursor.unbind())?)?;
            store.setattr("conn", conn)?;
            let states = Arc::new(std::sync::Mutex::new(Vec::new()));
            store.setattr(
                "messages",
                messages(py, published.clone().unbind(), states.clone(), None)?,
            )?;
            server.setattr("store", store)?;
            let views = Arc::new(AtomicUsize::new(0));
            let read_view = {
                let views = views.clone();
                let states = states.clone();
                let published = published.clone().unbind();
                PyCFunction::new_closure(py, None, None, move |args, _| {
                    let py = args.py();
                    let index = views.fetch_add(1, Relaxed);
                    let view = namespace(py)?;
                    view.setattr(
                        "messages",
                        messages(py, published.clone_ref(py), states.clone(), Some(index))?,
                    )?;
                    py.import("contextlib")?
                        .call_method1("nullcontext", (view,))
                        .map(Bound::unbind)
                })?
            };
            server.setattr("read_store", read_view)?;
            let writer = {
                let paused = paused.clone().unbind();
                let published = published.clone().unbind();
                let lock = lock.unbind();
                PyCFunction::new_closure(py, None, None, move |args, _| {
                    let py = args.py();
                    if !paused
                        .bind(py)
                        .call_method1("wait", (WAIT_SECONDS,))?
                        .is_truthy()?
                    {
                        return Ok(false);
                    }
                    let lock = lock.bind(py);
                    if !lock
                        .call_method1("acquire", (true, WAIT_SECONDS))?
                        .is_truthy()?
                    {
                        return Ok::<_, PyErr>(false);
                    }
                    let result = published.bind(py).call_method0("set");
                    lock.call_method0("release")?;
                    result?;
                    Ok(true)
                })?
            };
            let poll_time = namespace(py)?;
            let ticks = py
                .import("itertools")?
                .call_method1("count", (1.0, 0.001))?;
            poll_time.setattr("monotonic", ticks.getattr("__next__")?)?;
            let sleep = {
                let paused = paused.clone().unbind();
                let published = published.unbind();
                PyCFunction::new_closure(py, None, None, move |args, _| {
                    let py = args.py();
                    paused.bind(py).call_method0("set")?;
                    if !published
                        .bind(py)
                        .call_method1("wait", (WAIT_SECONDS,))?
                        .is_truthy()?
                    {
                        return Err(pyo3::exceptions::PyAssertionError::new_err(
                            "writer could not publish while the poll was paused",
                        ));
                    }
                    Ok(())
                })?
            };
            poll_time.setattr("sleep", sleep)?;
            Ok(Self {
                server,
                poll_time,
                writer: writer.into_any(),
                paused,
                states,
                views,
            })
        }

        /// Dispatch one HTTP request over byte streams and join the competing writer.
        fn request(&self, wait: bool) -> PyResult<(u16, serde_json::Value)> {
            let py = self.server.py();
            let path = if wait {
                "/v1/messages?since=0&wait_ms=1000"
            } else {
                "/v1/messages?since=0"
            };
            let wire = format!("GET {path} HTTP/1.1\r\nHost: fixture\r\nAuthorization: Bearer messages-fixture\r\nConnection: close\r\n\r\n");
            let bytes_io = py.import("io")?.getattr("BytesIO")?;
            let input = bytes_io.call1((pyo3::types::PyBytes::new(py, wire.as_bytes()),))?;
            let output = bytes_io.call0()?;
            let connection = namespace(py)?;
            connection.setattr("makefile", constant(py, input.unbind())?)?;
            connection.setattr("sendall", output.getattr("write")?)?;
            let handler = py
                .import("plangraph.keeper.api")?
                .getattr("KeeperHandler")?;
            let writer = if wait {
                let options = PyDict::new(py);
                options.set_item("target", &self.writer)?;
                options.set_item("daemon", true)?;
                let writer = py
                    .import("threading")?
                    .call_method("Thread", (), Some(&options))?;
                writer.call_method0("start")?;
                Some(writer)
            } else {
                None
            };
            let result = handler.call1((&connection, ("fixture", 0), &self.server));
            if let Some(writer) = writer {
                self.paused.call_method0("set")?;
                writer.call_method1("join", (2.0 * WAIT_SECONDS,))?;
                if writer.call_method0("is_alive")?.is_truthy()? {
                    return Err(pyo3::exceptions::PyAssertionError::new_err(
                        "message fixture writer exceeded its deadline",
                    ));
                }
            }
            result?;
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
    }

    /// Read the simulated row at the moment the real poll calls into its store.
    fn messages<'py>(
        py: Python<'py>,
        published: Py<PyAny>,
        states: ReadStates,
        view: Option<usize>,
    ) -> PyResult<Bound<'py, PyCFunction>> {
        PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let ready = published.bind(py).call_method0("is_set")?.is_truthy()?;
            states.lock().unwrap().push((view, ready));
            let rows = py.import("builtins")?.call_method0("list")?;
            if ready {
                let row = PyDict::new(py);
                row.set_item("seq", 1)?;
                rows.call_method1("append", (row,))?;
            }
            Ok::<_, PyErr>(rows.unbind())
        })
    }

    /// Return a fixed fixture value from a callable.
    fn constant(py: Python<'_>, value: Py<PyAny>) -> PyResult<Bound<'_, PyCFunction>> {
        PyCFunction::new_closure(py, None, None, move |args: &Bound<'_, PyTuple>, _| {
            value.clone_ref(args.py())
        })
    }

    /// Create an instance with only the attributes required at the fixture seam.
    fn namespace(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
        py.import("types")?.call_method0("SimpleNamespace")
    }
}

/// A competing writer publishes while the poll is outside the request lock.
#[test]
fn keeper_messages_wait_releases_lock_and_rereads_without_notify() {
    if let Some(_py) =
        test_interpreter(module_path!(), "keeper_messages_wait_releases_lock_and_rereads_without_notify")
    {
        messages_wait::exercise(true);
    }
}

/// A ready poll emits one timing record attributed to the authenticated router.
#[test]
fn keeper_messages_wait_emits_one_attributed_timing_record() {
    if let Some(_py) = test_interpreter(module_path!(), "keeper_messages_wait_emits_one_attributed_timing_record") {
        messages_wait::exercise(false);
    }
}
