use crate::{namespace, python, Clock, Patch};
use pyo3::{prelude::*, types::*};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};

/// Drive one cold build, three stale reads during refresh, and the rebuilt index.
#[test]
fn cold_read_builds_in_the_request_expired_read_serves_the_old_index() {
    python(|py| {
        let source = py.import("plangraph.keeper.context_sources")?;
        let clock = Clock::default();
        let _time = clock.install(&source)?;
        let git = namespace(py, &[])?;
        let repo = PyCFunction::new_closure(py, None, None, |_, _| ("repo", "ref"))?;
        let _repo = Patch::set(source.as_any(), "_repo_ref", repo.as_any())?;
        let calls = Arc::new(AtomicU64::new(0));
        let builds = calls.clone();
        let now = clock.clone();
        let build =
            PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<Py<PyDict>> {
                let git = args.get_item(0)?;
                let built = builds.fetch_add(1, Ordering::Relaxed) + 1;
                let result = PyDict::new(args.py());
                result.set_item("built", built)?;
                let index = PyDict::new(args.py());
                index.set_item(("repo", "ref"), (now.millis() as f64 / 1000.0, &result))?;
                git.setattr("_context_work_index", index)?;
                Ok(result.unbind())
            })?;
        let _build = Patch::set(source.as_any(), "work_index", build.as_any())?;
        let scheduled = Arc::new(Mutex::new(Vec::<Py<PyAny>>::new()));
        let tasks = scheduled.clone();
        let thread =
            PyCFunction::new_closure(py, None, None, move |args, kwargs| -> PyResult<Py<PyAny>> {
                let callback = kwargs.unwrap().get_item("target")?.unwrap().unbind();
                tasks.lock().unwrap().push(callback);
                let start = PyCFunction::new_closure(args.py(), None, None, |_, _| ())?;
                Ok(namespace(args.py(), &[("start", start.as_any())])?.unbind())
            })?;
        let lock = py.import("threading")?.getattr("Lock")?;
        let threads = namespace(py, &[("Thread", thread.as_any()), ("Lock", &lock)])?;
        let _threads = Patch::set(source.as_any(), "threading", &threads)?;
        let read = || -> PyResult<u64> {
            source
                .call_method1("work_index_cached", (&git, "demo"))?
                .get_item("built")?
                .extract()
        };
        assert_eq!(read()?, 1);
        assert_eq!(read()?, 1);
        let ttl: u64 = source
            .getattr("_REFS_TTL")?
            .call_method0("__int__")?
            .extract()?;
        clock.advance(ttl * 1000);
        for _ in 0..3 {
            assert_eq!(read()?, 1);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        let mut tasks = scheduled.lock().unwrap();
        assert_eq!(tasks.len(), 1);
        tasks.pop().unwrap().bind(py).call0()?;
        assert_eq!(read()?, 2);
        Ok(())
    });
}

/// Continuous marks cannot move the deadline past the first mark's maximum age.
#[test]
fn a_steady_stream_cannot_starve_the_file() {
    python(|py| {
        let module = py.import("plangraph.keeper.snapshot_writer")?;
        let clock = Clock::default();
        let _time = clock.install(&module)?;
        let writer = module
            .getattr("SnapshotWriter")?
            .call1((py.None(), 0.25, 0.5))?;
        for milliseconds in 0..=5 {
            assert_eq!(clock.millis(), milliseconds * 100);
            writer.call_method0("mark")?;
            let due: f64 = writer.call_method0("_due")?.extract()?;
            assert_eq!(
                (due * 1000.0).round() as u64,
                (clock.millis() + 250).min(500)
            );
            clock.advance(100);
        }
        Ok(())
    });
}
