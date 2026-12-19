use crate::{namespace, python, Clock, Patch};
use pyo3::{
    exceptions::{PyRuntimeError, PyStopIteration},
    prelude::*,
    types::*,
};
use serde_json::{json, Value};
use std::{
    fs,
    process::{Child, Command},
};

struct RunningChild(Child);

impl Drop for RunningChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A dead dispatcher settles the CLI wait without taking a poll tick.
#[test]
fn cli_wait_returns_after_the_dispatcher_died() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("runs/run-fixture");
    fs::create_dir_all(&directory).unwrap();
    let record = directory.join("record.json");
    let log = root.path().join("supervisor.stderr");
    let child = RunningChild(Command::new("sleep").arg("30").spawn().unwrap());
    let mut dispatcher = Command::new("true").spawn().unwrap();
    let pid = dispatcher.id();
    dispatcher.wait().unwrap();
    fs::write(log.with_extension("stderr.pid"), pid.to_string()).unwrap();
    fs::write(
        &record,
        json!({
            "run_id":"run-fixture", "status":"running", "started":1.0, "ended":null,
            "attempts":[], "pid":child.0.id(), "supervisor_stderr_path":log
        })
        .to_string(),
    )
    .unwrap();
    python(|py| {
        let service = py.import("plangraph.spawner.service")?;
        let clock = Clock::default();
        let _time = clock.install(&service)?;
        let tick = clock.clone();
        let poll = PyCFunction::new_closure(py, None, None, move |_, _| -> PyResult<()> {
            tick.advance(20);
            Err(PyRuntimeError::new_err(
                "wait polled after reconciling the dispatcher",
            ))
        })?;
        let complete = py.import("asyncio")?.getattr("sleep")?.unbind();
        let thread =
            PyCFunction::new_closure(py, None, None, move |args, kwargs| -> PyResult<Py<PyAny>> {
                let reply = args
                    .get_item(0)?
                    .call(args.get_slice(1, args.len()), kwargs)?;
                Ok(complete.bind(args.py()).call1((0, reply))?.unbind())
            })?;
        let async_calls = namespace(
            py,
            &[("to_thread", thread.as_any()), ("sleep", poll.as_any())],
        )?;
        let _async = Patch::set(service.as_any(), "asyncio", &async_calls)?;
        let stored = record.clone();
        let result =
            PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<Py<PyAny>> {
                let content = fs::read_to_string(&stored).unwrap();
                Ok(crate::json(args.py(), &content)?.unbind())
            })?;
        let state = root.path().to_str().unwrap().into_pyobject(py)?;
        let instance = namespace(
            py,
            &[("state", state.as_any()), ("result", result.as_any())],
        )?;
        let wait = service
            .getattr("SpawnService")?
            .call_method1("wait", (instance, "run-fixture"))?;
        assert!(wait.call_method1("send", (py.None(),))?.is_none());
        let end = wait.call_method1("send", (py.None(),)).unwrap_err();
        assert!(end.is_instance_of::<PyStopIteration>(py), "{end}");
        assert_eq!(clock.millis(), 0);
        let settled: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        assert_eq!(settled["status"], "failed");
        assert!(!settled["ended"].is_null());
        Ok(())
    });
}
