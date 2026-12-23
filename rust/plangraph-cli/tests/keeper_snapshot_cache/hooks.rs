//! Deterministic barriers at the daemon's Python capture, auth and publication seams.
use pyo3::{exceptions::PyRuntimeError, prelude::*, types::PyCFunction};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

/// Longer than the daemon's follower wait, so a paused capture can outlive it.
pub(super) const DEADLINE: Duration = Duration::from_secs(30);

/// Observe when the configured reader closes its transaction before a cache wait.
pub(super) fn watch_read_closures(py: Python<'_>, closed: Arc<AtomicUsize>) -> PyResult<()> {
    let db = py.import("plangraph.keeper.db")?;
    let transaction = db
        .getattr("read_transaction")?
        .getattr("__wrapped__")?
        .unbind();
    let base = py
        .import("contextlib")?
        .getattr("_GeneratorContextManager")?;
    let exit = base.getattr("__exit__")?.unbind();
    let on_exit = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let result = exit.bind(args.py()).call(args, kwargs)?;
        closed.fetch_add(1, Relaxed);
        Ok::<_, PyErr>(result.unbind())
    })?;
    let methods = pyo3::types::PyDict::new(py);
    let descriptor = py
        .import("functools")?
        .call_method1("partialmethod", (on_exit,))?;
    methods.set_item("__exit__", descriptor)?;
    let subclass = py
        .import("builtins")?
        .call_method1("type", ("MeasuredRead", (base,), methods))?
        .unbind();
    let wrap = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let py = args.py();
        let kwargs = kwargs
            .cloned()
            .unwrap_or_else(|| pyo3::types::PyDict::new(py));
        subclass
            .bind(py)
            .call1((transaction.bind(py), args, kwargs))
            .map(Bound::unbind)
    })?;
    db.setattr("read_transaction", wrap)
}

/// Locate dependencies installed in the active Python used by the PostgreSQL CI job.
pub(super) fn install_packages(py: Python<'_>) -> PyResult<()> {
    let mut command = super::test_python::command();
    command.args(["-m", "sysconfig"]);
    let output = pg_worker_core::test_process::execute(
        &command,
        Instant::now() + DEADLINE,
        pg_worker_core::test_process::Streams::Capture,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "Python fixture package discovery failed"
    );
    let packages = String::from_utf8(output.stdout).unwrap();
    let extra = std::env::var_os("PLANGRAPH_TEST_PG_PYTHONPATH");
    for path in extra.iter().flat_map(std::env::split_paths) {
        py.import("site")?.call_method1("addsitedir", (path,))?;
    }
    let site = py.import("site")?;
    for (name, path) in packages
        .lines()
        .filter_map(|line| line.trim().split_once(" = "))
    {
        if matches!(name, "purelib" | "platlib") {
            site.call_method1("addsitedir", (path.trim_matches('"'),))?;
        }
    }
    Ok(())
}

/// Verify that the real HTTP response sends its status after releasing the Keeper lock.
pub(super) fn require_unlocked_response(py: Python<'_>) -> PyResult<()> {
    let handler = py
        .import("plangraph.keeper.api")?
        .getattr("KeeperHandler")?;
    let send = handler.getattr("send_response")?.unbind();
    let probe = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let handler = args.get_item(0)?;
        let locked = handler
            .getattr("server")?
            .getattr("lock")?
            .call_method0("_is_owned")?
            .is_truthy()?;
        if locked
            && handler
                .getattr("path")?
                .extract::<String>()?
                .starts_with("/v1/snapshot")
        {
            return Err(pyo3::exceptions::PyAssertionError::new_err(
                "snapshot response held the Keeper lock",
            ));
        }
        send.bind(args.py()).call(args, kwargs).map(Bound::unbind)
    })?;
    let descriptor = py
        .import("functools")?
        .call_method1("partialmethod", (probe,))?;
    handler.setattr("send_response", descriptor)
}

/// Simulate a body writer timeout after the real HTTP handler has sent its headers.
pub(super) fn time_out_snapshot_body(py: Python<'_>) -> PyResult<()> {
    let handler = py
        .import("plangraph.keeper.api")?
        .getattr("KeeperHandler")?;
    let end = handler.getattr("end_headers")?.unbind();
    let probe = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
        let py = args.py();
        let result = end.bind(py).call(args, kwargs)?;
        let handler = args.get_item(0)?;
        if handler.getattr("path")?.extract::<String>()? == "/v1/snapshot?body-timeout=1" {
            let fail = PyCFunction::new_closure(py, None, None, |_, _| -> PyResult<()> {
                Err(pyo3::exceptions::PyTimeoutError::new_err(
                    "fixture body timeout",
                ))
            })?;
            handler.getattr("wfile")?.setattr("write", fail)?;
        }
        Ok::<_, PyErr>(result.unbind())
    })?;
    let descriptor = py
        .import("functools")?
        .call_method1("partialmethod", (probe,))?;
    handler.setattr("end_headers", descriptor)
}

#[derive(Default)]
pub(super) struct Hook {
    calls: AtomicUsize,
    pause: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
    value: Mutex<Option<Py<PyAny>>>,
    fail: Mutex<Option<(&'static str, &'static str)>>,
}

impl Hook {
    /// Install a wrapper that still calls the normal daemon function on success.
    pub(super) fn install(self: &Arc<Self>, module: &Bound<'_, PyAny>, name: &str) -> PyResult<()> {
        let original = module.getattr(name)?.unbind();
        let probe = Arc::clone(self);
        let callback = PyCFunction::new_closure(module.py(), None, None, move |args, kwargs| {
            let py = args.py();
            probe.calls.fetch_add(1, Relaxed);
            let barrier = probe.pause.lock().unwrap().take();
            if let Some((entered, release)) = barrier {
                py.detach(move || {
                    entered
                        .send(())
                        .map_err(|_| PyRuntimeError::new_err("fixture barrier closed"))?;
                    release
                        .recv_timeout(DEADLINE)
                        .map_err(|_| PyRuntimeError::new_err("fixture barrier expired"))
                })?;
            }
            if let Some((module, name)) = probe.fail.lock().unwrap().take() {
                let error = py.import(module)?.getattr(name)?.call1(("statement",))?;
                return Err(PyErr::from_value(error));
            }
            if let Some(value) = probe.value.lock().unwrap().take() {
                return Ok(value);
            }
            original.bind(py).call(args, kwargs).map(Bound::unbind)
        })?;
        module.setattr(name, callback)
    }

    /// Count real entries including failed invocations.
    pub(super) fn count(&self) -> usize {
        self.calls.load(Relaxed)
    }

    /// Wait for the next call to reach its barrier.
    pub(super) fn pause(&self) -> Paused {
        let (entered, reached) = mpsc::channel();
        let (release, paused) = mpsc::channel();
        assert!(self
            .pause
            .lock()
            .unwrap()
            .replace((entered, paused))
            .is_none());
        Paused { reached, release }
    }

    /// Substitute one observed value to exercise the daemon refusal path.
    pub(super) fn replace(&self, value: Py<PyAny>) {
        *self.value.lock().unwrap() = Some(value);
    }

    /// Raise the specified class on the next invocation.
    pub(super) fn fail(&self, module: &'static str, name: &'static str) {
        *self.fail.lock().unwrap() = Some((module, name));
    }
}

pub(super) struct Paused {
    reached: mpsc::Receiver<()>,
    release: mpsc::Sender<()>,
}

impl Paused {
    /// Establish that the operation reached the barrier before changing fixture inputs.
    pub(super) fn reached(&self) {
        self.reached.recv_timeout(DEADLINE).unwrap();
    }
}

impl Drop for Paused {
    /// Release the daemon even when an assertion inside the fixture failed.
    fn drop(&mut self) {
        let _ = self.release.send(());
    }
}

/// Wait only for an observable fixture milestone, within the test deadline.
pub(super) fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + DEADLINE;
    loop {
        if let Some(result) = check() {
            return result;
        }
        assert!(
            Instant::now() < deadline,
            "snapshot fixture milestone did not occur"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Capture native stderr and restore it before redisplaying an assertion failure.
pub(super) struct Journal {
    saved: std::os::fd::OwnedFd,
    file: tempfile::NamedTempFile,
}

impl Journal {
    /// Redirect only this isolated test process's journal.
    pub(super) fn new() -> Self {
        use std::os::fd::{AsRawFd, FromRawFd};
        let file = tempfile::NamedTempFile::new().unwrap();
        let saved = unsafe { libc::dup(libc::STDERR_FILENO) };
        assert!(saved >= 0);
        let saved = unsafe { std::os::fd::OwnedFd::from_raw_fd(saved) };
        assert!(unsafe { libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO) } >= 0);
        Self { saved, file }
    }

    /// Read completed records already written to the private capture.
    pub(super) fn text(&self) -> String {
        std::fs::read_to_string(self.file.path()).unwrap()
    }

    /// Wait for records emitted after the server wrote the HTTP bodies.
    pub(super) fn records(&self, event: &str, count: usize) -> Vec<String> {
        until(|| {
            let event = format!("keeper: {event} ");
            let rows: Vec<_> = self
                .text()
                .split_inclusive('\n')
                .filter(|line| line.ends_with('\n'))
                .map(str::trim_end)
                .filter(|line| line.starts_with(&event))
                .map(ToOwned::to_owned)
                .collect();
            (rows.len() >= count).then_some(rows)
        })
    }
}

impl Drop for Journal {
    /// Preserve panic diagnostics from the interval during which stderr was redirected.
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        unsafe { libc::dup2(self.saved.as_raw_fd(), libc::STDERR_FILENO) };
        if std::thread::panicking() {
            eprintln!("{}", self.text());
        }
    }
}

/// Keep fixture traffic on loopback and bound stalls on both methods.
pub(super) fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into()
}
