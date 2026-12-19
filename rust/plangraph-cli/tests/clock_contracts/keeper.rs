use crate::{namespace, python, Clock, Patch};
use pyo3::{prelude::*, types::*};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::Duration;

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

struct RunningWriter<'py>(Bound<'py, PyAny>);

impl Drop for RunningWriter<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.0.call_method0("stop") {
            error.print(self.0.py());
        }
    }
}

/// The live writer builds during a steady stream that never allows a quiet interval.
#[test]
fn a_steady_stream_cannot_starve_the_file() {
    python(|py| {
        let module = py.import("plangraph.keeper.snapshot_writer")?;
        let clock = Clock::default();
        let _time = clock.install(&module)?;
        let lock = py.import("threading")?.getattr("RLock")?.call0()?;
        let server = namespace(py, &[("lock", &lock), ("system", py.None().bind(py))])?;
        let writer = module
            .getattr("SnapshotWriter")?
            .call1((server, 0.2, 0.5))?;
        let builds = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&builds);
        let publish_clock = clock.clone();
        let publish = PyCFunction::new_closure(py, None, None, move |_, _| {
            recorded.lock().unwrap().push(publish_clock.millis());
        })?;
        let _publish = Patch::set(module.as_any(), "write_snapshot", publish.as_any())?;
        let (waiting, mut sleeps) = mpsc::channel();
        let condition = writer.getattr("_cond")?;
        let real_wait = condition.getattr("wait")?.unbind();
        let wait = PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<()> {
            let _ = waiting.send(());
            real_wait.bind(args.py()).call0()?;
            Ok(())
        })?;
        let _wait = Patch::set(&condition, "wait", wait.as_any())?;
        let mut await_wait = || {
            let sleeps = &mut sleeps;
            py.detach(move || sleeps.recv_timeout(Duration::from_secs(10)))
                .expect("writer reached its next condition wait");
        };
        writer.call_method0("start")?;
        let _worker = RunningWriter(writer.clone());
        await_wait();
        for _ in 0..32 {
            writer.call_method0("mark")?;
            await_wait();
            clock.advance(50);
        }
        let observed = builds.lock().unwrap().clone();
        assert!(observed.len() >= 2, "builds at {observed:?}");
        assert!(observed[0] <= 500, "builds at {observed:?}");
        assert!(observed[1] < clock.millis(), "builds at {observed:?}");
        Ok(())
    });
}
