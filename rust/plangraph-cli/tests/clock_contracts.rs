//! Drive the existing Keeper and planner entry points with Rust-owned clocks.

mod clock_contracts {
    #[cfg(target_os = "linux")]
    pub mod devstack;
    pub mod keeper;
    pub mod planner;
    #[cfg(target_os = "linux")]
    pub mod reap;
    pub mod transport;
}

use pyo3::{prelude::*, types::*};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};

static PYTHON: Mutex<()> = Mutex::new(());

/// Scope patches to a single interpreter fixture even when Rust tests run concurrently.
fn python(test: impl FnOnce(Python<'_>) -> PyResult<()>) {
    let _guard = PYTHON.lock().unwrap_or_else(|e| e.into_inner());
    Python::attach(|py| {
        let sys = py.import("sys").unwrap();
        let path = sys.getattr("path").unwrap().cast_into::<PyList>().unwrap();
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/../../src");
        path.insert(0, source).unwrap();
        let _path = ImportPath(path);
        let result = test(py);
        if let Err(error) = result {
            error.print(py);
            panic!("clock contract failed");
        }
    });
}

struct ImportPath<'py>(Bound<'py, PyList>);

impl Drop for ImportPath<'_> {
    fn drop(&mut self) {
        self.0.del_item(0).expect("restore Python import path");
    }
}

/// Replace a Python fixture dependency and restore it on error or unwind.
struct Patch<'py>(Bound<'py, PyAny>, &'static str, Bound<'py, PyAny>);

impl<'py> Patch<'py> {
    fn set(
        object: &Bound<'py, PyAny>,
        name: &'static str,
        value: &Bound<'py, PyAny>,
    ) -> PyResult<Self> {
        let old = object.getattr(name)?;
        object.setattr(name, value)?;
        Ok(Self(object.clone(), name, old))
    }
}

impl Drop for Patch<'_> {
    fn drop(&mut self) {
        self.0
            .setattr(self.1, &self.2)
            .expect("restore test dependency");
    }
}

/// Construct a fixture object using only the attributes supplied by the Rust test.
fn namespace<'py>(
    py: Python<'py>,
    fields: &[(&str, &Bound<'py, PyAny>)],
) -> PyResult<Bound<'py, PyAny>> {
    let args = PyDict::new(py);
    for (name, value) in fields {
        args.set_item(*name, *value)?;
    }
    py.import("types")?
        .getattr("SimpleNamespace")?
        .call((), Some(&args))
}

#[derive(Clone, Default)]
struct Clock(Arc<AtomicU64>);

impl Clock {
    /// Read an elapsed millisecond count without consulting the host clock.
    fn millis(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    /// Advance simulated work by the time consumed by the fixture.
    fn advance(&self, millis: u64) {
        self.0.fetch_add(millis, Ordering::Relaxed);
    }

    /// Give a production module a private monotonic time provider.
    fn install<'py>(&self, module: &Bound<'py, PyModule>) -> PyResult<Patch<'py>> {
        let py = module.py();
        let clock = self.clone();
        let sleeping = self.clone();
        let monotonic =
            PyCFunction::new_closure(py, None, None, move |_, _| clock.millis() as f64 / 1000.0)?;
        let sleep = PyCFunction::new_closure(py, None, None, move |args, _| -> PyResult<()> {
            let seconds: f64 = args.get_item(0)?.extract()?;
            sleeping.advance((seconds * 1000.0).round() as u64);
            Ok(())
        })?;
        Patch::set(
            module.as_any(),
            "time",
            &namespace(
                py,
                &[("monotonic", monotonic.as_any()), ("sleep", sleep.as_any())],
            )?,
        )
    }
}

/// Decode fixture data with the same JSON types as the live inputs.
fn json<'py>(py: Python<'py>, input: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import("json")?.call_method1("loads", (input,))
}
