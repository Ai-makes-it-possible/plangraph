use crate::{namespace, python, Clock, Patch};
use pyo3::{prelude::*, types::*};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// A harness that ignores TERM is killed only after its grace is consumed.
#[test]
fn term_ignorer() {
    python(|py| {
        let path = py.import("sys")?.getattr("path")?.cast_into::<PyList>()?;
        path.insert(0, concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/e2e"))?;
        let module = py.import("rtp1_local_util");
        path.del_item(0)?;
        let module = module?;
        let temp = tempfile::tempdir().unwrap();
        let recorded = temp.path().join("pids");
        let proc = temp.path().join("proc");
        fs::create_dir(&recorded).unwrap();
        fs::create_dir_all(proc.join("202")).unwrap();
        fs::create_dir_all(proc.join("self")).unwrap();
        fs::write(recorded.join("202"), "202").unwrap();
        fs::write(proc.join("202/stat"), "202 (fixture) S ").unwrap();
        fs::write(proc.join("202/cmdline"), b"fixture\0").unwrap();
        fs::write(
            proc.join("202/environ"),
            format!("PG_FAKE_PID_DIR={}\0", recorded.display()),
        )
        .unwrap();
        let path = py.import("pathlib")?.getattr("Path")?.unbind();
        let object = path.bind(py).call1((recorded.to_str().unwrap(),))?;
        let root = proc.clone();
        let fake =
            PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<Py<PyAny>> {
                let source: String = args.get_item(0)?.extract()?;
                let translated = source.strip_prefix("/proc/").map_or_else(
                    || PathBuf::from(source.as_str()),
                    |suffix| root.join(suffix),
                );
                Ok(path
                    .bind(args.py())
                    .call1((translated.to_str().unwrap(),))?
                    .unbind())
            })?;
        let _paths = Patch::set(module.as_any(), "Path", fake.as_any())?;
        let clock = Clock::default();
        let _time = clock.install(&module)?;
        let events = Arc::new(Mutex::new(Vec::new()));
        let observed = events.clone();
        let elapsed = clock.clone();
        let kill = PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<()> {
            let pid: u64 = args.get_item(0)?.extract()?;
            let signal: i32 = args.get_item(1)?.extract()?;
            assert_eq!(pid, 202);
            observed.lock().unwrap().push((signal, elapsed.millis()));
            if signal == libc::SIGKILL {
                fs::write(proc.join("202/stat"), "202 (fixture) Z ").unwrap();
            }
            Ok(())
        })?;
        let os = "posix".into_pyobject(py)?;
        let _process = Patch::set(
            module.as_any(),
            "os",
            &namespace(py, &[("name", os.as_any()), ("kill", kill.as_any())])?,
        )?;
        assert_eq!(
            module
                .call_method1("reap_recorded", (object, 0.1))?
                .extract::<Vec<u64>>()?,
            [202]
        );
        assert_eq!(
            *events.lock().unwrap(),
            [(libc::SIGTERM, 0), (libc::SIGKILL, 100)]
        );
        Ok(())
    });
}
